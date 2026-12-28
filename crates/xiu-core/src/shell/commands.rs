//! The line editor extends the window's registry with its own actions. In
//! particular, remote callers cannot clear this editor or make it exit.

use std::sync::LazyLock;

use super::{ConsoleId, Effect, LineKind, Origin, Shell};
use crate::profiles::{NewStart, Offer, Profiles};
use xiu_command::{
    Command, Context, Help, LocalRegistry, Output, OutputClosed, ProfileRequest, Rating, TabInfo,
    TabRequest, format_help,
};

// A paste can enter several commands in one event. Bound outstanding work
// by the number of child tabs a window can hold.
const MAX_TAB_REQUESTS: usize = 64;

// What one question in the window can hold.
const MAX_ASKED: usize = 8;
const ASKS: &str = "The window asks first whether a profile may start this. Answer there";
const ASKS_ENOUGH: &str = "The window still asks about earlier changes. Answer there first";
const SAID_NO: &str = "The answer in the window was no. It does not ask again for a minute";

const KEYBOARD: [Help; 2] = [
    Help {
        name: &["keymap"],
        help: "shows, selects or tests a keyboard layout",
        usage: "keymap [list|set NAME|test NAME]",
        rating: Rating::Act,
    },
    Help {
        name: &["keyscan"],
        help: "shows how Xiu reads each key",
        usage: "keyscan",
        rating: Rating::Act,
    },
];

/// Keyboard state belongs to the app, which handles these before editor dispatch.
pub fn register_keyboard<L: Clone>(registry: &mut LocalRegistry<L>, handler: L) {
    for entry in KEYBOARD {
        registry
            .register_handler(entry, handler.clone())
            .expect("unique keyboard command");
    }
}

enum Handler {
    Window(Box<dyn Command>),
    Local(xiu_command::LocalCommand),
    Editor(fn(&mut Shell, &str) -> Effect),
}

struct Commands {
    registry: LocalRegistry<Handler>,
    // Keep the display paths joined for the menu's borrowed names.
    names: Vec<(String, &'static str)>,
}

impl Commands {
    fn new() -> Self {
        use Rating::{Act, Query};
        let mut shared = xiu_command::builtins();
        shared.register(xiu_command::current_scheme()).unwrap();
        let mut registry = shared.into_local(Handler::Window);
        let mut add = |name: &'static [&'static str], help, usage, rating, run| {
            registry
                .register_handler(
                    Help {
                        name,
                        help,
                        usage,
                        rating,
                    },
                    Handler::Editor(run),
                )
                .expect("unique editor command");
        };
        add(
            &["clear"],
            "clears the screen and the scrollback",
            "clear",
            Act,
            Shell::clear,
        );
        add(
            &["echo"],
            "prints what follows it",
            "echo [TEXT]",
            Query,
            Shell::echo,
        );
        add(&["exit"], "closes the window", "exit", Act, Shell::exit);
        add(
            &["whoami"],
            "the account Xiu runs as on this computer",
            "whoami",
            Query,
            Shell::whoami,
        );
        for command in xiu_command::local_commands() {
            registry
                .register_handler(command.help, Handler::Local(command))
                .expect("unique local command");
        }
        let names = registry
            .help()
            .map(|e| (e.name.join(" "), e.help))
            .collect();
        Self { registry, names }
    }
}

fn editor() -> &'static Commands {
    static ALL: LazyLock<Commands> = LazyLock::new(Commands::new);
    &ALL
}

/// The registry in menu order, before the app's two keyboard actions.
pub fn commands() -> Vec<(&'static str, &'static str)> {
    editor()
        .names
        .iter()
        .map(|(name, what)| (name.as_str(), *what))
        .collect()
}

fn entries() -> impl Iterator<Item = Help> {
    editor().registry.help().chain(KEYBOARD)
}

/// The complete list in exactly the same order and format as typed help.
pub fn help_lines() -> Vec<String> {
    entries().map(|entry| format_help(&entry)).collect()
}

fn parse(args: &[String]) -> Option<ProfileRequest<'_>> {
    let (verb, rest) = args.split_first()?;
    ProfileRequest::parse(verb, rest)
}

/// The words that [`parse`] reads as `request`.
fn words(request: ProfileRequest<'_>) -> Vec<String> {
    let words = match request {
        ProfileRequest::List => vec!["list"],
        ProfileRequest::Show(name) => vec!["show", name],
        ProfileRequest::New(name, url) => ["new", name].into_iter().chain(url).collect(),
        ProfileRequest::Set(name, field, value) => vec!["set", name, field, value],
        ProfileRequest::Delete(name) => vec!["delete", name],
    };
    words.into_iter().map(str::to_owned).collect()
}

// The wire already has argument boundaries. In the editor, keep the rest
// of the line verbatim for a literal file path or a multi-word title.
fn editor_words(mut line: &str) -> Vec<String> {
    let mut words = Vec::new();
    line = line.trim_start();
    while !line.is_empty() {
        if words == ["open"]
            || words == ["tab", "new"]
            || (words.len() == 3 && words[..2] == ["tab", "rename"])
            || (words.len() == 3 && words[..2] == ["profile", "new"])
            || (words.len() == 4 && words[..2] == ["profile", "set"])
        {
            words.push(line.to_owned());
            break;
        }
        let end = line.find(char::is_whitespace).unwrap_or(line.len());
        words.push(line[..end].to_owned());
        line = line[end..].trim_start();
    }
    words
}

impl Shell {
    /// Consume a title request once, including when the command came over the wire.
    pub fn take_title(&mut self) -> Option<String> {
        self.requested_title.take()
    }

    pub fn take_times(&mut self) -> Option<bool> {
        self.requested_times.take()
    }

    /// Snapshot in the owning window's current display order.
    pub fn set_tabs(&mut self, tabs: Vec<TabInfo>) {
        self.tabs = tabs;
    }

    /// The window's own terminal, which is not among its tabs.
    pub fn set_console_info(&mut self, console: TabInfo) {
        self.console_info = Some(console);
    }

    /// One paste can contain several requests. Drain them in input order.
    pub fn take_tab(&mut self) -> Option<TabRequest> {
        self.requested_tabs.pop_front()
    }

    pub fn profiles(&self) -> &Profiles {
        &self.profiles
    }

    /// Called by the reader of the kept profiles. A read must never trigger a write.
    pub fn restore_profiles(&mut self, profiles: Profiles) {
        self.profiles = profiles;
        self.profiles_changed = false;
        self.consoles.clear();
    }

    /// At most one subscription per profile. Never kept.
    pub fn bind_console(&mut self, name: &str) -> Option<ConsoleId> {
        self.profiles.get(name)?;
        if let Some((id, _)) = self.consoles.iter().find(|(_, n)| n == name) {
            return Some(*id);
        }
        self.last_console = self.last_console.checked_add(1)?;
        let id = ConsoleId(self.last_console);
        self.consoles.push((id, name.into()));
        Some(id)
    }

    pub fn console(&self, id: ConsoleId) -> Option<crate::grid::Console> {
        let (_, name) = self.consoles.iter().find(|(bound, _)| *bound == id)?;
        Some(self.profiles.get(name)?.console())
    }

    /// The opacity of the profile bound to `id`: none where it follows the window's.
    pub fn profile_opacity(&self, id: ConsoleId) -> Option<u8> {
        let (_, name) = self.consoles.iter().find(|(bound, _)| *bound == id)?;
        self.profiles.get(name)?.opacity
    }

    /// Coalesce multiple edits within a single event into one save.
    pub fn take_profile_change(&mut self) -> Option<Profiles> {
        let edits = self.profiles.take_edits();
        std::mem::take(&mut self.profiles_changed).then(|| self.profiles.with_edits(edits))
    }

    /// The collection the window kept after another window had changed it. Open tabs
    /// stay bound to their profile as far as it is still there.
    pub fn merge_profiles(&mut self, profiles: Profiles) {
        self.profiles = profiles;
        self.profiles_changed = false;
        self.consoles
            .retain(|(_, name)| self.profiles.get(name).is_some());
    }

    /// The preferences screen takes the same arguments as the command after "profile".
    pub fn profile_command(&mut self, args: &[String]) -> Result<String, &'static str> {
        self.commit_profile(parse(args).ok_or(xiu_command::PROFILE_USAGE)?)
    }

    /// Gives a profile the session of an offer, chosen on the preferences screen.
    pub fn choose_program(&mut self, name: &str, offer: &Offer) -> Result<(), &'static str> {
        let changed = self.profiles.choose(name, offer)?;
        self.profiles_changed |= changed;
        Ok(())
    }

    /// The programs found on this computer, once someone looked.
    pub fn offers(&self) -> Option<&[Offer]> {
        self.offers.as_deref()
    }

    pub fn set_offers(&mut self, offers: Vec<Offer>) {
        self.offers = Some(offers);
    }

    /// The settings or the page of a new tab show them next. The window looks for them.
    pub fn want_offers(&mut self) {
        self.offers_wanted = true;
    }

    pub fn take_offers_wanted(&mut self) -> bool {
        std::mem::take(&mut self.offers_wanted)
    }

    /// The profiles as they are with every change that waits for an answer.
    fn with_asked(&self) -> Profiles {
        let mut next = self.profiles.clone();
        for args in &self.asked {
            if let Some(request) = parse(args) {
                // One that no longer fits is left out, now and with the answer.
                let _ = next.apply(request, &self.schemes);
            }
        }
        next
    }

    /// Whether changes wait for an answer in the window.
    pub fn asks(&self) -> bool {
        !self.asked.is_empty()
    }

    /// What would start if the waiting changes were made. Empty while there is nothing to ask.
    pub fn asked_starts(&self) -> Vec<NewStart> {
        if self.asked.is_empty() {
            return Vec::new();
        }
        self.with_asked().new_starts(&self.profiles)
    }

    /// The answer to the question that showed `shown`. Yes holds only for exactly that: when
    /// something changed since, nothing is made and the question is asked anew. False then.
    pub fn answer_asked(&mut self, shown: &[NewStart], yes: bool) -> bool {
        if yes {
            if self.asked_starts() != shown {
                return false;
            }
            for args in std::mem::take(&mut self.asked) {
                if let Some(request) = parse(&args) {
                    let _ = self.commit_profile(request);
                }
            }
        }
        self.asked.clear();
        true
    }

    /// After a no, other programs cannot make the window ask for a while.
    pub fn pause_asking(&mut self, paused: bool) {
        self.asking_paused = paused;
    }

    /// Makes the change `request`, whoever asks for it.
    fn commit_profile(&mut self, request: ProfileRequest<'_>) -> Result<String, &'static str> {
        let (text, changed) = self.profiles.apply(request, &self.schemes)?;
        match request {
            ProfileRequest::Set(old, "name", new) => {
                if let Some((_, name)) = self.consoles.iter_mut().find(|(_, n)| n == old) {
                    new.clone_into(name);
                }
            }
            ProfileRequest::Delete(name) => self.consoles.retain(|(_, n)| n != name),
            _ => {}
        }
        self.profiles_changed |= changed;
        Ok(text)
    }

    /// Transfer the fresh scene to the owning window exactly once.
    pub fn take_scene_reset(&mut self) -> Option<crate::scene::Scene> {
        self.requested_scene.take()
    }

    /// Called only for an explicit Enter in the root editor. Pasted lines
    /// go through regular dispatch and cannot initiate a local viewer action.
    pub fn submit_local(&mut self) -> Option<xiu_command::LocalAction> {
        if !self.overlay || self.full_said {
            return None;
        }
        let words = editor_words(self.editor.text());
        let (Handler::Local(command), args) = editor().registry.lookup_handler(&words)? else {
            return None;
        };
        let action = command.parse(args).ok()?;
        self.input_changes += 1;
        self.scroll = 0;
        self.preedit.clear();
        self.pasted = false;
        let line = self.editor.take();
        self.push(format!("{}{line}", super::PROMPT), LineKind::Input);
        self.history.push(&line);
        Some(action)
    }

    pub fn complete(&mut self) -> Effect {
        if !self.overlay || !self.preedit.is_empty() {
            return Effect::None;
        }
        let (text, cursor) = self.input();
        let line = &text[..cursor];
        if text[cursor..].starts_with(|c: char| !c.is_whitespace()) {
            return Effect::None;
        }
        let values = xiu_command::CompletionValues {
            tabs: self.tabs.len(),
            schemes: &self.schemes,
            profiles: &self
                .profiles
                .all()
                .iter()
                .map(|p| p.name.as_str())
                .collect::<Vec<_>>(),
            layouts: &xiu_term::layout::Layout::ALL.map(|layout| layout.name()),
        };
        let choices = xiu_command::complete(self.command_help().into_iter(), line, &values);
        match choices.as_slice() {
            [] => Effect::None,
            [word] => {
                let prefix = line.rsplit(char::is_whitespace).next().unwrap_or_default();
                let mut suffix = word[prefix.len()..].to_owned();
                // The last profile argument is literal, including trailing spaces.
                let literal = matches!(
                    line[..line.len() - prefix.len()]
                        .split_whitespace()
                        .collect::<Vec<_>>()
                        .as_slice(),
                    ["profile", "set", _, _]
                );
                if cursor == text.len() && !literal {
                    suffix.push(' ');
                }
                self.key(super::Key::Text(suffix))
            }
            _ => {
                self.scroll = 0;
                self.push(choices.join("  "), LineKind::Output);
                Effect::Redraw
            }
        }
    }

    pub(super) fn run(&mut self, line: &str) -> Effect {
        self.dispatch(&editor().registry, line)
    }

    fn dispatch(&mut self, registry: &LocalRegistry<Handler>, line: &str) -> Effect {
        let words = editor_words(line);
        let Some(first) = words.first() else {
            return Effect::Redraw;
        };
        match registry.lookup_handler(&words) {
            Some((Handler::Window(command), args)) => {
                let mut out = Lines::default();
                command.run(self, args, &mut out);
                for (kind, bytes) in out.0 {
                    for text in String::from_utf8_lossy(&bytes).lines() {
                        self.push(text.to_owned(), kind);
                    }
                }
                Effect::Redraw
            }
            Some((Handler::Local(command), args)) => {
                if matches!(args, [flag] if flag == "--help" || flag == "-h") {
                    self.push(xiu_command::describe(&command.help), LineKind::Output);
                } else if let Err(usage) = command.parse(args) {
                    self.push(format!("usage: {usage}"), LineKind::Error);
                } else {
                    self.push(
                        "Press Enter at the prompt to run this command".into(),
                        LineKind::Error,
                    );
                }
                Effect::Redraw
            }
            Some((Handler::Editor(run), args)) => {
                if first != "echo" && !args.is_empty() {
                    let entry = registry
                        .help()
                        .find(|e| e.name == [first.as_str()])
                        .unwrap();
                    if matches!(args, [flag] if flag == "--help" || flag == "-h") {
                        self.push(xiu_command::describe(&entry), LineKind::Output);
                    } else {
                        self.push(format!("usage: {}", entry.usage), LineKind::Error);
                    }
                    return Effect::Redraw;
                }
                // The editor's echo preserves extra spaces beyond the first separator.
                let tail = &line.trim_start()[first.len()..];
                run(self, tail.strip_prefix(char::is_whitespace).unwrap_or(tail))
            }
            None => {
                self.push(
                    format!("{first}: unknown command (help lists the commands)"),
                    LineKind::Error,
                );
                Effect::Redraw
            }
        }
    }

    fn clear(&mut self, _: &str) -> Effect {
        self.scrollback_changes += 1;
        self.scrollback_clears += 1;
        self.scrollback_pushed = 0;
        self.view_generation += 1;
        self.lines.clear();
        self.scroll = 0;
        Effect::Redraw
    }

    fn echo(&mut self, tail: &str) -> Effect {
        self.push(tail.trim_end().to_owned(), LineKind::Output);
        Effect::Redraw
    }

    fn whoami(&mut self, _: &str) -> Effect {
        self.push(self.info.account.clone(), LineKind::Output);
        Effect::Redraw
    }

    fn exit(&mut self, _: &str) -> Effect {
        Effect::Exit
    }
}

// Preserve channel order and join consecutive chunks before decoding UTF-8.
#[derive(Default)]
struct Lines(Vec<(LineKind, Vec<u8>)>);

impl Lines {
    fn append(&mut self, kind: LineKind, bytes: &[u8]) {
        if let Some((last, buf)) = self.0.last_mut()
            && *last == kind
        {
            buf.extend_from_slice(bytes);
        } else {
            self.0.push((kind, bytes.to_vec()));
        }
    }
}

impl Output for Lines {
    fn stdout(&mut self, bytes: &[u8]) -> Result<(), OutputClosed> {
        self.append(LineKind::Output, bytes);
        Ok(())
    }
    fn stderr(&mut self, bytes: &[u8]) -> Result<(), OutputClosed> {
        self.append(LineKind::Error, bytes);
        Ok(())
    }
}

impl Context for Shell {
    fn command_help(&self) -> Vec<Help> {
        entries().collect()
    }
    fn version(&self) -> &str {
        &self.info.version
    }
    fn backend_text(&self) -> String {
        let adapter = self.info.adapter.trim();
        if adapter.is_empty() {
            self.info.renderer.clone()
        } else {
            format!("{} · {adapter}", self.info.renderer)
        }
    }
    fn schemes(&self) -> &[(String, String)] {
        &self.schemes
    }
    fn active_scheme(&self) -> Option<&str> {
        self.scheme()
    }
    fn set_scheme(&mut self, name: &str) -> bool {
        let choice = if name.eq_ignore_ascii_case("none") {
            None
        } else if let Some((found, _)) = self
            .schemes
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
        {
            Some(found.clone())
        } else {
            return false;
        };
        self.scheme = choice;
        self.scheme_changed = true;
        true
    }
    fn row(&self) -> &[String] {
        &self.row
    }
    fn row_plugins(&self) -> &[String] {
        &self.row_plugins
    }
    fn set_row(&mut self, plugins: &[String]) -> bool {
        let known = self.row_known(plugins);
        if known {
            self.row = plugins.to_vec();
            self.row_changed = true;
        }
        known
    }
    fn row_colours(&self) -> &str {
        Shell::row(self).1
    }
    fn row_colour_sets(&self) -> &[String] {
        &self.row_colour_sets
    }
    fn set_row_colours(&mut self, name: &str) -> bool {
        let Some(found) = self.row_colour_sets.iter().position(|set| set == name) else {
            return false;
        };
        self.row_colours = found;
        self.row_changed = true;
        true
    }
    fn opacity(&self) -> xiu_command::Opacity {
        self.opacity
    }
    fn set_opacity(&mut self, opacity: xiu_command::Opacity) -> bool {
        let ok = xiu_command::Opacity::in_range(opacity.percent);
        if ok && self.opacity != opacity {
            self.opacity = opacity;
            self.opacity_changed = true;
        }
        ok
    }
    fn opacity_limits(&self) -> (Option<&str>, Option<&str>) {
        let (solid, sharp) = &self.opacity_limits;
        (solid.as_deref(), sharp.as_deref())
    }
    fn see_through_profile(&self) -> bool {
        let mut own = self.profiles.all().iter().filter_map(|p| p.opacity);
        own.any(|percent| percent < 100)
    }
    fn row_at(&self) -> &str {
        self.row_at.name()
    }
    fn set_row_at(&mut self, place: &str) -> bool {
        let at = crate::controls::RowAt::named(place);
        if let Some(at) = at {
            self.choose_row_at(at);
        }
        at.is_some()
    }
    fn right_click(&self) -> &str {
        self.right_click.name()
    }
    fn set_right_click(&mut self, to: &str) -> bool {
        let to = crate::controls::RightClick::named(to);
        if let Some(to) = to {
            self.choose_right_click(to);
        }
        to.is_some()
    }
    fn new_tabs(&self) -> &str {
        self.new_tabs.name()
    }
    fn set_new_tabs(&mut self, to: &str) -> bool {
        let to = crate::controls::NewTabs::named(to);
        if let Some(to) = to {
            self.choose_new_tabs(to);
        }
        to.is_some()
    }
    fn recent(&self) -> Option<usize> {
        self.recents.on().then(|| self.recents.list().len())
    }
    fn set_recent(&mut self, on: bool) {
        self.keep_recents(on);
    }
    fn clear_recent(&mut self) {
        self.clear_recents();
    }
    fn frames(&self) -> bool {
        self.frames
    }
    fn set_frames(&mut self, on: bool) {
        self.choose_frames(on);
    }
    fn mystify(&self) -> bool {
        self.animation()
    }
    fn set_mystify(&mut self, on: bool) {
        self.set_animation(on);
    }
    fn overlay(&self) -> bool {
        self.overlay()
    }
    fn set_overlay(&mut self, shown: bool) {
        self.set_overlay(shown);
    }
    fn set_title(&mut self, title: &str) {
        self.requested_title = Some(title.to_owned());
    }
    fn set_times(&mut self, shown: bool) {
        self.requested_times = Some(shown);
    }
    fn tabs(&self) -> &[TabInfo] {
        &self.tabs
    }
    fn console(&self) -> Option<&TabInfo> {
        self.console_info.as_ref()
    }
    fn request_tab(&mut self, request: TabRequest) -> bool {
        if self.requested_tabs.len() >= MAX_TAB_REQUESTS {
            return false;
        }
        self.requested_tabs.push_back(request);
        true
    }
    fn profile(&mut self, request: ProfileRequest<'_>) -> Result<String, &'static str> {
        if self.origin == Origin::Hand
            || matches!(request, ProfileRequest::List | ProfileRequest::Show(_))
        {
            return self.commit_profile(request);
        }
        let mut next = self.profiles.clone();
        match next.apply(request, &self.schemes) {
            Ok(_) if next.new_starts(&self.profiles).is_empty() => {
                return self.commit_profile(request);
            }
            Ok(_) => {}
            // It may build on a change that waits.
            Err(reason) => {
                if self.asked.is_empty() || self.with_asked().apply(request, &self.schemes).is_err()
                {
                    return Err(reason);
                }
            }
        }
        if self.origin == Origin::Outside && self.asking_paused {
            return Err(SAID_NO);
        }
        let args = words(request);
        if !self.asked.contains(&args) {
            if self.asked.len() >= MAX_ASKED {
                return Err(ASKS_ENOUGH);
            }
            self.asked.push(args);
        }
        Err(ASKS)
    }
    fn reset_scene(&mut self, args: &[String]) -> Result<(), &'static str> {
        self.requested_scene = Some(crate::scene::command(args)?);
        Ok(())
    }
}

#[cfg(test)]
#[path = "asked_tests.rs"]
mod asked_tests;

#[cfg(test)]
mod tests {
    use super::super::{Key, ShellInfo};
    use super::*;
    use xiu_command::{
        Rating::{Act, Query},
        Status, Where,
    };

    fn shell() -> Shell {
        let mut shell = Shell::new(ShellInfo {
            version: "1".into(),
            renderer: "test".into(),
            adapter: String::new(),
            account: "test".into(),
        });
        shell.set_overlay(true);
        shell
    }

    fn enter(shell: &mut Shell, text: &str) {
        shell.key(Key::Text(text.into()));
        shell.key(Key::Enter);
    }

    #[test]
    fn prompt_completes_live_values_and_requires_enter_for_local_actions() {
        let mut root = shell();
        root.key(Key::Text("profile set def".into()));
        root.complete();
        assert_eq!(root.input().0, "profile set default ");
        root.key(Key::Text("bel".into()));
        root.complete();
        root.key(Key::Text("of".into()));
        root.complete();
        assert_eq!(root.input().0, "profile set default bell off");
        root.key(Key::Enter);
        assert!(!root.profiles().get("default").unwrap().bell);
        root.paste("paste 1\n");
        assert_eq!(root.lines().last().unwrap().kind, LineKind::Error);
        assert!(root.submit_local().is_none());
        root.key(Key::Text("zoom 1 in".into()));
        assert_eq!(
            root.submit_local(),
            Some(xiu_command::LocalAction::Terminal(
                1,
                xiu_command::TerminalAction::Larger
            ))
        );
        assert!(root.submit_local().is_none());
        enter(&mut root, "scroll x up");
        assert!(
            root.lines()
                .last()
                .unwrap()
                .text
                .starts_with("usage: scroll <n|console>")
        );
        enter(&mut root, "exit extra");
        assert_eq!(root.lines().last().unwrap().text, "usage: exit");
    }

    #[test]
    fn preferences_have_commands_for_each_setting() {
        use crate::menu::{
            Action, MenuOutcome,
            preferences::{Field, Preferences},
        };
        let mut root = shell();
        let fields = xiu_command::complete(
            root.command_help().into_iter(),
            "profile set default ",
            &Default::default(),
        );
        let mut missing = Vec::new();
        for panel in [
            None,
            Some(Field::Details),
            Some(Field::Ground),
            Some(Field::Url),
            Some(Field::Program),
            Some(Field::Startup),
        ] {
            let mut prefs = Preferences::new(&root);
            if let Some(field) = panel {
                prefs.answer(
                    &mut root,
                    MenuOutcome::Activate(Action::Preference(field)),
                    false,
                );
            }
            for item in prefs.menu.items {
                let path = match item.id {
                    "profile.new" => "profile new",
                    "profile.delete" => "profile delete",
                    "profile.keyboard" => "keyboard",
                    "window.ground" | "window.opacity" | "window.cells" | "window.blur" => {
                        "opacity"
                    }
                    "window.tabs" => "row",
                    "window.right-click" => "right-click",
                    "window.new-tabs" => "new-tabs",
                    "window.recent" => "recent",
                    // Only a person switches it: a program in a tab could give a command.
                    "window.ask-quit" => continue,
                    "profile.pick" | "profile.cycle" => "profile show",
                    "profile.done" | "profile.back" | "profile.save" | "profile.cancel"
                    | "profile.apply" => continue,
                    id => {
                        let field = match id {
                            "profile.append" | "profile.remove" => "startup",
                            "profile.scroll" => "scrollback",
                            _ if id.starts_with("profile.offer.") => "program",
                            _ => id.strip_prefix("profile.").unwrap_or(""),
                        };
                        if !fields.iter().any(|f| f == field) {
                            missing.push(id);
                        }
                        "profile set"
                    }
                };
                if !root.command_help().iter().any(|e| e.name.join(" ") == path) {
                    missing.push(item.id);
                }
            }
        }
        assert!(
            missing.is_empty(),
            "missing preference commands: {missing:?}"
        );
    }

    #[test]
    fn every_window_menu_leaf_has_a_named_command() {
        fn visit(items: &[crate::menu::MenuItem], missing: &mut Vec<&'static str>) {
            for item in items {
                if !item.children.is_empty() {
                    visit(&item.children, missing);
                    continue;
                }
                let name = match item.id {
                    "xiu.root" => "root",
                    "xiu.view.text" => "overlay",
                    "xiu.view.frames" => "frames",
                    "xiu.help" => "help",
                    "xiu.sessions" => "preferences",
                    "xiu.sessions.new" => "new-tab",
                    "xiu.close.window" => "exit",
                    _ => "",
                };
                if !commands().iter().any(|(path, _)| *path == name) {
                    missing.push(item.id);
                }
            }
        }
        let mut missing = Vec::new();
        visit(&crate::menu::window_menu().items, &mut missing);
        assert!(missing.is_empty(), "missing window commands: {missing:?}");
    }
    #[test]
    fn registry_is_the_only_dispatch_and_pins_every_path() {
        let window = xiu_command::builtins();
        let registry = &editor().registry;
        let paths: Vec<_> = registry
            .help()
            .map(|h| (h.name.join(" "), h.rating))
            .collect();
        let mut expected = vec![
            ("backend".to_string(), Query),
            ("clear".into(), Act),
            ("console".into(), Act),
            ("echo".into(), Query),
            ("exit".into(), Act),
            ("frames".into(), Act),
            ("help".into(), Query),
            ("mystify".into(), Act),
            ("opacity".into(), Act),
            ("open".into(), Act),
            ("overlay".into(), Act),
            ("profile".into(), Act),
            ("profile delete".into(), Act),
            ("profile list".into(), Act),
            ("profile new".into(), Act),
            ("profile set".into(), Act),
            ("profile show".into(), Act),
            ("right-click".into(), Act),
            ("recent".into(), Act),
            ("new-tabs".into(), Act),
            ("root".into(), Act),
            ("row".into(), Act),
            ("scene".into(), Act),
            ("scheme".into(), Query),
            ("scheme list".into(), Query),
            ("scheme set".into(), Act),
            ("tab".into(), Act),
            ("times".into(), Act),
            ("title".into(), Act),
            ("version".into(), Query),
            ("whoami".into(), Query),
        ];
        expected.extend(
            [
                "preferences",
                "keyboard",
                "new-tab",
                "copy",
                "paste",
                "select-all",
                "clear-tab",
                "open-link",
                "reveal-link",
                "find",
                "mark",
                "scroll",
                "zoom",
                "osc52",
            ]
            .map(|n| (n.to_string(), Act)),
        );
        expected.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(paths, expected);
        for path in window.help() {
            assert!(registry.help().any(|entry| entry == path));
            let args = path.name.iter().map(|s| s.to_string()).collect::<Vec<_>>();
            let Some((Handler::Window(command), [])) = registry.lookup_handler(&args) else {
                panic!("window command shadowed: {path:?}");
            };
            assert_eq!(command.runs_on(), Where::UiThread);
        }

        // Even an old built-in must go unknown when its registration is absent.
        let mut shell = shell();
        for (name, _) in paths {
            let before = shell.lines().count();
            assert_eq!(
                shell.dispatch(&LocalRegistry::default(), &name),
                Effect::Redraw
            );
            assert_eq!(shell.lines().count(), before + 1);
            assert_eq!(shell.lines().last().unwrap().kind, LineKind::Error);
        }
    }

    #[test]
    fn help_matches_the_menu_then_keyboard_and_explains_each_path() {
        let mut shell = shell();
        enter(&mut shell, "help");
        let listed = shell
            .lines()
            .filter(|l| l.kind == LineKind::Output)
            .map(|l| l.text.clone())
            .collect::<Vec<_>>();
        let mut keyboard = LocalRegistry::default();
        register_keyboard(&mut keyboard, ());
        assert_eq!(
            keyboard
                .help()
                .map(|e| (e.name[0], e.rating))
                .collect::<Vec<_>>(),
            [("keymap", Act), ("keyscan", Act)]
        );
        let expected = commands()
            .into_iter()
            .map(|(name, help)| format!("{name:<11} {help}"))
            .chain(keyboard.help().map(|h| format_help(&h)))
            .collect::<Vec<_>>();
        assert_eq!(listed, expected);
        assert_eq!(listed, help_lines());
        for item in entries() {
            enter(&mut shell, &format!("help {}", item.name.join(" ")));
            assert_eq!(
                shell.lines().last().unwrap().text,
                format!("{}  {}", item.usage, item.help)
            );
        }
        enter(&mut shell, "help scheme nonexistent");
        let last = shell.lines().last().unwrap();
        assert_eq!(last.kind, LineKind::Error);
        assert!(
            last.text
                .starts_with("help: no such command: scheme nonexistent; commands: backend, "),
            "{}",
            last.text
        );
    }

    #[test]
    fn font_help_and_typed_edits_share_the_preference_fields() {
        let mut root = shell();
        enter(&mut root, "help profile set");
        let usage = &root.lines().last().unwrap().text;
        for text in [
            "font family name",
            "size 8–64",
            "line-height",
            "letter-spacing",
            "padding",
            "Ctrl+=",
            "Ctrl+-",
            "Ctrl+0",
            "Sessions & Preferences > Profile",
        ] {
            assert!(usage.contains(text), "{text}");
        }
        for setting in [
            "font Test Mono",
            "size 22",
            "line-height 1.45",
            "letter-spacing 3",
            "padding 14",
        ] {
            enter(&mut root, &format!("profile set default {setting}"));
        }
        enter(&mut root, "profile show default");
        for setting in [
            "font Test Mono",
            "size 22",
            "line-height 145",
            "letter-spacing 3",
            "padding 14",
        ] {
            assert!(
                root.lines()
                    .any(|l| l.kind == LineKind::Output && l.text == setting)
            );
        }
        assert!(root.take_profile_change().is_some());
        assert_eq!(root.take_tab(), None);
    }

    #[test]
    fn typed_profile_commands_share_one_transaction_with_the_settings_screen() {
        let mut root = shell();
        enter(&mut root, "help profile");
        assert!(
            root.lines()
                .last()
                .unwrap()
                .text
                .starts_with(xiu_command::PROFILE_USAGE)
        );
        enter(&mut root, "profile list");
        assert!(
            root.lines()
                .any(|l| l.text == "default (default)  shell://")
        );
        assert_eq!(root.take_profile_change(), None);
        enter(&mut root, "profile new dev shell://");
        enter(&mut root, "help profile set");
        let help = &root.lines().last().unwrap().text;
        assert!(help.contains("|args|") && help.contains("SSH accepts -4 or -6"));
        enter(&mut root, "profile set dev args -NoLogo -NoProfile");
        enter(&mut root, "profile set dev folder project  dir ");
        root.profile_command(&["set", "dev", "bell", "off"].map(String::from))
            .unwrap();
        enter(&mut root, "profile show dev");
        assert!(root.lines().any(|l| l.text == "args -NoLogo -NoProfile"));
        assert!(root.lines().any(|l| l.text == "folder project  dir "));
        assert!(root.lines().any(|l| l.text == "bell off"));
        let saved = root.take_profile_change().unwrap();
        assert_eq!(root.take_profile_change(), None);
        assert_eq!(saved.get("dev").unwrap().folder, "project  dir ");
        assert_eq!(saved.get("dev").unwrap().args, ["-NoLogo", "-NoProfile"]);
        assert!(!saved.get("dev").unwrap().bell);
        assert_eq!(root.take_tab(), None);

        let mut other = shell();
        assert!(other.profiles().get("dev").is_none());
        other.restore_profiles(saved.clone());
        enter(&mut other, "profile set dev bell off");
        enter(&mut other, "profile show dev");
        assert_eq!(other.take_profile_change(), None);
        enter(&mut other, "profile delete dev");
        assert_eq!(other.take_profile_change(), Some(Profiles::default()));
        assert_eq!(root.profiles(), &saved);
    }

    #[test]
    fn profile_show_prints_each_field_that_profile_set_takes() {
        let mut root = shell();
        enter(&mut root, "profile new dev");
        let show = |root: &Shell| root.profiles().show("dev").unwrap();
        assert!(show(&root).lines().any(|l| l == "startup -"));
        enter(&mut root, "profile set default startup dev,default");
        // the list belongs to no single profile
        assert!(show(&root).lines().any(|l| l == "startup dev,default"));
        let shown = show(&root);
        let mut shown: Vec<_> = shown
            .lines()
            .map(|l| l.split(' ').next().unwrap())
            .collect();
        shown.sort_unstable();
        let fields = xiu_command::builtins().complete("profile set dev ", &Default::default());
        assert_eq!(shown, fields);
    }

    #[test]
    fn profile_urls_preserve_editor_spaces_and_are_checked() {
        assert_eq!(
            editor_words("profile new two file:///two  spaces "),
            ["profile", "new", "two", "file:///two  spaces "],
        );
        assert_eq!(
            editor_words("profile set two url file:///two  spaces "),
            ["profile", "set", "two", "url", "file:///two  spaces "],
        );
        let mut root = shell();
        enter(&mut root, "profile set default url shell://host");
        let last = root.lines().last().unwrap();
        assert_eq!(last.kind, LineKind::Error);
        assert_eq!(last.text, "Session URL refused");
        assert_eq!(root.profiles(), &Profiles::default());
        assert_eq!(root.take_profile_change(), None);
        assert_eq!(root.take_tab(), None);
    }

    #[test]
    fn profile_wire_arity_and_refusals_never_echo_arguments_or_change_state() {
        let registry = xiu_command::builtins();
        let mut root = shell();
        for args in [
            &["profile"][..],
            &["profile", "bad"],
            &["profile", "list", "extra"],
            &["profile", "show"],
            &["profile", "new"],
            &["profile", "new", "dev", "shell://", "extra"],
            &["profile", "set", "default", "folder"],
            &["profile", "set", "default", "folder", "dir", "extra"],
            &["profile", "delete", "default", "extra"],
            &["profile", "set", "default", "url", "shell://private"],
            &["profile", "new", "dev", "shell://private"],
        ] {
            let words: Vec<_> = args.iter().map(|s| s.to_string()).collect();
            let (command, args) = registry.lookup(&words).unwrap();
            let mut output = Lines::default();
            let status = command.run(&mut root, args, &mut output);
            let expected = if words.last().unwrap() == "shell://private" {
                assert_eq!(status, Status::Refused);
                "Session URL refused\n".to_owned()
            } else {
                assert_eq!(status, Status::Usage);
                // Each entry names its own usage; an unknown verb never echoes the word.
                let verb = if words.len() == 2 && words[1] == "bad" {
                    "profile: unknown verb; say list, show, set, new or delete\n"
                } else {
                    ""
                };
                format!("{verb}usage: {}\n", command.usage())
            };
            assert_eq!(output.0, [(LineKind::Error, expected.into_bytes())]);
            assert_eq!(root.profiles(), &Profiles::default());
            assert_eq!(root.take_profile_change(), None);
        }
    }

    #[test]
    fn tab_list_uses_the_current_snapshot_and_cannot_inject_rows() {
        let mut shell = shell();
        enter(&mut shell, "tab");
        assert_eq!(shell.lines().last().unwrap().text, "no tabs");
        shell.set_tabs(vec![
            TabInfo {
                title: "work 修".into(),
                url: "shell://".into(),
                state: "running",
            },
            TabInfo {
                title: "title\nnext".into(),
                url: "file:///a\u{202e}b".into(),
                state: "failed start",
            },
        ]);
        enter(&mut shell, "tab");
        assert_eq!(
            shell
                .lines()
                .filter(|l| l.kind == LineKind::Output)
                .map(|l| l.text.as_str())
                .collect::<Vec<_>>(),
            [
                "no tabs",
                "1  work 修  shell://  running",
                "2  title�next  file:///a�b  failed start"
            ]
        );
        shell.set_tabs(Vec::new());
        enter(&mut shell, "tab");
        assert_eq!(shell.lines().last().unwrap().text, "no tabs");
        assert_eq!(shell.take_tab(), None);
    }

    #[test]
    fn tab_0_is_the_console_the_rest_count_from_one_and_addresses_reach_the_host_verbatim() {
        use TabRequest::*;
        let mut shell = shell();
        for (line, action) in [
            ("tab 0", Select(0)),
            ("tab rename 0 name", Rename(0, "name".into())),
            ("tab 12", Select(12)),
            ("tab next", Next),
            ("tab prev", Prev),
            ("tab close", Close(None)),
            ("tab close 3", Close(Some(3))),
            ("console", Console),
            ("root", Root),
            ("tab rename 2 dev  修", Rename(2, "dev  修".into())),
            (
                "  tab   new  file:///two  spaces ",
                Open("file:///two  spaces ".into()),
            ),
            (" open   file:///a   b", Open("file:///a   b".into())),
            ("open shell:// trailing", Open("shell:// trailing".into())),
            ("tab new unknown://", Open("unknown://".into())),
        ] {
            enter(&mut shell, line);
            assert_eq!(shell.take_tab(), Some(action), "{line}");
            assert_eq!(shell.take_tab(), None);
        }
        enter(&mut shell, "help tab");
        assert!(
            shell.lines().last().unwrap().text.starts_with(
                "tab [list|<n>|next|prev|new [<url>]|close [<n>]|rename <n> <title>]  "
            )
        );
        enter(&mut shell, "help open");
        assert!(
            shell
                .lines()
                .last()
                .unwrap()
                .text
                .starts_with("open <url>  ")
        );
    }

    #[test]
    fn invalid_tab_arguments_never_enqueue_or_echo_a_wire_argument() {
        let mut shell = shell();
        let registry = xiu_command::builtins();
        for words in [
            &["tab", "-1"][..],
            &["tab", "+1"],
            &["tab", "9999999999999999999999999999"],
            &["tab", "next", "extra"],
            &["tab", "close", "1", "2"],
            &["tab", "rename", "1"],
            &["tab", "rename", "2", " "],
            &["tab", "rename", "1", "a\nb"],
            &["tab", "rename", "1", "a\u{202e}b"],
            &["tab", "rename", "1", &"x".repeat(1025)],
            &["tab", "new", "shell://", "extra"],
            &["open"],
            &["open", "  "],
            &["open", "shell://", "extra"],
        ] {
            let words = words.iter().map(|s| s.to_string()).collect::<Vec<_>>();
            let (command, args) = registry.lookup(&words).unwrap();
            let mut out = Lines::default();
            assert_eq!(
                command.run(&mut shell, args, &mut out),
                Status::Usage,
                "{words:?}"
            );
            assert_eq!(shell.take_tab(), None);
            let expected = format!("usage: {}\n", command.usage());
            assert_eq!(out.0, [(LineKind::Error, expected.into_bytes())]);
        }
    }

    #[test]
    fn a_paste_queues_in_order_with_a_bound() {
        use TabRequest::*;
        let mut root = shell();
        let text = "tab new wsl://\nopen file:///a  b\ntab prev\n";
        root.paste(text);
        assert_eq!(root.take_tab(), Some(Open("wsl://".into())));
        assert_eq!(root.take_tab(), Some(Open("file:///a  b".into())));
        assert_eq!(root.take_tab(), Some(Prev));
        assert_eq!(root.take_tab(), None);
        root.paste(&"tab next\n".repeat(MAX_TAB_REQUESTS + 1));
        assert_eq!(root.lines().last().unwrap().kind, LineKind::Error);
        for _ in 0..MAX_TAB_REQUESTS {
            assert_eq!(root.take_tab(), Some(Next));
        }
        assert_eq!(root.take_tab(), None);
    }

    #[test]
    fn scene_rejects_extra_words_without_resetting_or_echoing_them() {
        let mut shell = shell();
        enter(&mut shell, "help scene");
        assert_eq!(
            shell.lines().last().unwrap().text,
            "scene reset  puts turned text flat again"
        );
        for line in ["scene", "scene turn", "scene reset extra"] {
            enter(&mut shell, line);
            let last = shell.lines().last().unwrap();
            assert_eq!(last.kind, LineKind::Error);
            assert_eq!(last.text, "usage: scene reset");
            assert_eq!(shell.take_scene_reset(), None);
        }
        enter(&mut shell, "scene reset");
        assert_eq!(
            shell.take_scene_reset(),
            Some(crate::scene::Scene::default())
        );
        assert_eq!(shell.take_scene_reset(), None);
    }

    #[test]
    fn title_requests_are_consumed_once_and_unsafe_titles_are_refused() {
        let mut shell = shell();
        enter(&mut shell, "title a 修 workspace");
        assert_eq!(shell.take_title().as_deref(), Some("a 修 workspace"));
        assert_eq!(shell.take_title(), None);
        let registry = xiu_command::builtins();
        let (cmd, _) = registry.lookup(&["title".into()]).unwrap();
        for text in [
            "",
            " ",
            "a\0b",
            "a\nb",
            "a\rb",
            "a\u{202e}b",
            &"修".repeat(342),
        ] {
            assert_eq!(
                cmd.run(&mut shell, &[text.into()], &mut Lines::default()),
                Status::Usage
            );
            assert_eq!(shell.take_title(), None);
        }
        let text = "x".repeat(1024);
        assert_eq!(
            cmd.run(
                &mut shell,
                std::slice::from_ref(&text),
                &mut Lines::default()
            ),
            Status::Done
        );
        assert_eq!(shell.take_title(), Some(text));
    }
}
