//! The window's callable set. Local editor actions never enter this registry.

use crate::{
    Command, Context, Help, Output, OutputClosed, ProfileRequest, Rating, Registry, Status,
    TabRequest, Where,
};

pub const DEFAULT_MARK: &str = "(default)";
type Result = std::result::Result<Status, Stop>;
type Action = fn(&mut dyn Context, &[String], &mut dyn Output) -> Result;

/// How an action ends early. Every builtin reports a wrong argument shape the same way:
/// an optional `NAME: detail` line, then `usage: USAGE` from its own entry, status Usage.
enum Stop {
    Usage(Option<String>),
    Closed,
}

impl From<OutputClosed> for Stop {
    fn from(_: OutputClosed) -> Self {
        Self::Closed
    }
}

fn wrong<T>() -> std::result::Result<T, Stop> {
    Err(Stop::Usage(None))
}

fn wrong_because<T>(detail: String) -> std::result::Result<T, Stop> {
    Err(Stop::Usage(Some(detail)))
}

/// Echoed words never carry control or direction characters back to the screen.
fn shown(word: &str) -> String {
    word.replace(unsafe_char, "\u{fffd}")
}

struct Builtin(Help, Action);

impl Command for Builtin {
    fn name(&self) -> &'static [&'static str] {
        self.0.name
    }
    fn help(&self) -> &'static str {
        self.0.help
    }
    fn usage(&self) -> &'static str {
        self.0.usage
    }
    fn rating(&self) -> Rating {
        self.0.rating
    }
    fn runs_on(&self) -> Where {
        Where::UiThread
    }
    fn run(&self, ctx: &mut dyn Context, args: &[String], out: &mut dyn Output) -> Status {
        if matches!(args, [only] if only == "--help" || only == "-h") {
            return match line(out, &describe(&self.0)) {
                Ok(status) => status,
                Err(_) => Status::Failed,
            };
        }
        match (self.1)(ctx, args, out) {
            Ok(status) => status,
            Err(Stop::Closed) => Status::Failed,
            Err(Stop::Usage(detail)) => {
                let mut text = String::new();
                if let Some(detail) = detail {
                    text = format!("{}: {detail}\n", self.0.name.join(" "));
                }
                text.push_str(&format!("usage: {}\n", self.0.usage));
                match out.stderr(text.as_bytes()) {
                    Ok(()) => Status::Usage,
                    Err(OutputClosed) => Status::Failed,
                }
            }
        }
    }
}

pub fn builtins() -> Registry {
    use Rating::{Act, Query};
    let mut registry = Registry::default();
    let mut add = |name: &'static [&'static str], help, usage, rating, action: Action| {
        registry
            .register(Builtin(
                Help {
                    name,
                    help,
                    usage,
                    rating,
                },
                action,
            ))
            .expect("unique built-in command");
    };
    add(
        &["backend"],
        "the renderer drawing this shell, and its adapter",
        "backend",
        Query,
        backend,
    );
    add(
        &["help"],
        "lists these commands or explains one",
        "help [command]",
        Query,
        help,
    );
    add(
        &["mystify"],
        "the animation behind the text: on, off, or switched",
        "mystify [on|off]",
        Act,
        mystify,
    );
    add(
        &["overlay"],
        "shows or hides the text (also F13 and Ctrl+Shift+`)",
        "overlay [on|off|toggle]",
        Act,
        overlay,
    );
    add(
        &["scheme", "list"],
        "lists the available schemes",
        "scheme list",
        Query,
        scheme_list,
    );
    add(
        &["scheme", "set"],
        "chooses a background demo or turns it off",
        "scheme set NAME|none",
        Act,
        scheme_set,
    );
    add(
        &["title"],
        "sets the title until the program changes it",
        "title TEXT",
        Act,
        title,
    );
    add(&["version"], "Xiu's version", "version", Query, version);
    // New commands go to the end: the IDs that logs already hold stay true.
    add(
        &["scene"],
        "puts turned text flat again",
        "scene reset",
        Act,
        scene,
    );
    add(
        &["times"],
        "shows or hides row arrival times in the terminal",
        "times on|off",
        Act,
        times,
    );
    // Even listing the URLs requires the same session as the window.
    add(
        &["tab"],
        "lists, switches, opens, closes or renames session tabs",
        TAB_USAGE,
        Act,
        tab,
    );
    add(
        &["open"],
        "opens a session URL in a new tab",
        "open <url>",
        Act,
        open,
    );
    // Even list and show expose the user's profile names, folders and addresses.
    add(
        &["profile"],
        "manages profiles and the tabs that open with the window",
        PROFILE_USAGE,
        Act,
        profile_verb,
    );
    add(
        &["profile", "list"],
        "lists the profiles, the default and the startup list",
        "profile list",
        Act,
        |ctx, args, out| profile(ctx, "list", args, out),
    );
    add(
        &["profile", "show"],
        "shows one profile's settings, and the startup list",
        "profile show <name>",
        Act,
        |ctx, args, out| profile(ctx, "show", args, out),
    );
    add(
        &["profile", "set"],
        "edits settings and fonts (Sessions & Preferences > Profile)",
        concat!(
            "profile set <name> <field> <value> (name|url|program|args|folder, layout, scheme amber|ice|window scheme name, ",
            "scrollback, bell on|off, default on, startup name,name, font family name, size 8–64 px, ",
            "line-height 100–200 percent or 1.00–2.00, letter-spacing 0–16 px, padding 0–64 px, opacity 30–100 percent. ",
            "startup is the list of profiles that open with the window, whatever <name> is. ",
            "Use - to reset program, args, folder, scheme, startup, font, size or opacity. ",
            "Ctrl+= increases tab size, Ctrl+- decreases it, Ctrl+0 restores profile size. ",
            "A program is a full path or a name found in PATH. ",
            "Separate args with spaces, quote words with spaces, write \"\" for a quote inside. ",
            "Without a program, shell accepts -NoLogo -NoProfile -NoExit -i -l --login --norc --noprofile. ",
            "WSL accepts -d \"Distro name\" -u user. SSH accepts -4 or -6 and optional -C. ",
            "Telnet accepts --enter crlf|cr|lf --echo on|off --text koi8-r and the like.)"
        ),
        Act,
        |ctx, args, out| profile(ctx, "set", args, out),
    );
    add(
        &["profile", "new"],
        "creates a profile (shell:// unless specified)",
        "profile new <name> [<url>]",
        Act,
        |ctx, args, out| profile(ctx, "new", args, out),
    );
    add(
        &["profile", "delete"],
        "removes a profile that is not the default or in the startup list",
        "profile delete <name>",
        Act,
        |ctx, args, out| profile(ctx, "delete", args, out),
    );
    // New commands go here, at the end: an older command keeps its number in the audit records.
    add(
        &["row"],
        "shows or sets what stands at the right of the row of tabs, the row's colours and its place",
        ROW_USAGE,
        Act,
        row,
    );
    add(
        &["opacity"],
        "shows or sets how much of the window's ground there is: the rest is see-through",
        OPACITY_USAGE,
        Act,
        opacity,
    );
    add(
        &["root"],
        "goes to the commands of Xiu, its own command line",
        "root",
        Act,
        |ctx, args, out| go(ctx, args, out, TabRequest::Root),
    );
    add(
        &["console"],
        "goes to the console, the window's terminal that has no tab",
        "console",
        Act,
        |ctx, args, out| go(ctx, args, out, TabRequest::Console),
    );
    add(
        &["right-click"],
        "shows or sets whose a right click is while a program takes the mouse; Shift gives it to the other",
        RIGHT_CLICK_USAGE,
        Act,
        right_click,
    );
    add(
        &["new-tabs"],
        "shows or sets what a new tab is: the page of session options, or the default profile",
        NEW_TABS_USAGE,
        Act,
        new_tabs,
    );
    add(
        &["recent"],
        "keeps the last ten sessions for the page of a new tab, or not, or forgets them",
        RECENT_USAGE,
        Act,
        recent,
    );
    add(
        &["frames"],
        "shows or hides the frames a second at the upper right of the window",
        FRAMES_USAGE,
        Act,
        frames,
    );
    registry
}

/// Only a physical submission at the local prompt may initiate these actions.
/// In particular, neither the wire Context nor a pasted newline is a viewer gesture.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LocalAction {
    NewTab,
    Preferences,
    Keyboard,
    /// In the tab of this number, or in the console, which is [`CONSOLE`].
    Terminal(usize, TerminalAction),
}

/// The console among the numbers of the tabs, which begin at one. It is also meant by its name.
pub const CONSOLE: usize = 0;
const CONSOLE_NAME: &str = "console";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TerminalAction {
    Copy,
    Paste,
    SelectAll,
    Find,
    Mark,
    Clear,
    Clipboard(bool),
    OpenLink(String),
    RevealLink(String),
    Larger,
    Smaller,
    Reset,
    Top,
    Bottom,
    PageUp,
    PageDown,
    Up,
    Down,
}

use TerminalAction::*;

const ZOOM: &[(&str, TerminalAction)] = &[("in", Larger), ("out", Smaller), ("reset", Reset)];
const SCROLL: &[(&str, TerminalAction)] = &[
    ("up", Up),
    ("down", Down),
    ("page-up", PageUp),
    ("page-down", PageDown),
    ("top", Top),
    ("bottom", Bottom),
];
const OSC52: &[(&str, TerminalAction)] = &[("on", Clipboard(true)), ("off", Clipboard(false))];

enum Arguments {
    None(LocalAction),
    Tab(TerminalAction),
    Choice(&'static [(&'static str, TerminalAction)]),
    Link(fn(String) -> TerminalAction),
}

pub struct LocalCommand {
    pub help: Help,
    arguments: Arguments,
}

impl LocalCommand {
    pub fn parse(&self, args: &[String]) -> std::result::Result<LocalAction, &'static str> {
        let usage = self.help.usage;
        let Some((first, tail)) = args.split_first() else {
            return match &self.arguments {
                Arguments::None(action) => Ok(action.clone()),
                _ => Err(usage),
            };
        };
        let tab = terminal(first).ok_or(usage)?;
        let action = match (&self.arguments, tail) {
            (Arguments::Tab(action), []) => action.clone(),
            (Arguments::Choice(choices), [word]) => choices
                .iter()
                .find(|(value, _)| word == value)
                .ok_or(usage)?
                .1
                .clone(),
            (Arguments::Link(make), [uri])
                if !uri.is_empty()
                    && uri.len() <= 4096
                    && !uri.contains(char::is_whitespace)
                    && !uri.contains(unsafe_char) =>
            {
                make(uri.clone())
            }
            _ => return Err(usage),
        };
        Ok(LocalAction::Terminal(tab, action))
    }

    pub(crate) fn takes_tab(&self) -> bool {
        !matches!(self.arguments, Arguments::None(_))
    }

    pub(crate) fn choices(&self) -> &'static [(&'static str, TerminalAction)] {
        match self.arguments {
            Arguments::Choice(values) => values,
            _ => &[],
        }
    }
}

/// Keep local handlers separate from the server's callable set and audit IDs.
pub fn local_commands() -> impl Iterator<Item = LocalCommand> {
    use Arguments::{Choice, Link, Tab};
    let entry = |name, help, usage, arguments| LocalCommand {
        help: Help {
            name,
            help,
            usage,
            rating: Rating::Act,
        },
        arguments,
    };
    [
        entry(
            &["new-tab"],
            "opens a new tab, in which one picks the session",
            "new-tab",
            Arguments::None(LocalAction::NewTab),
        ),
        entry(
            &["preferences"],
            "opens Sessions & Preferences",
            "preferences",
            Arguments::None(LocalAction::Preferences),
        ),
        entry(
            &["keyboard"],
            "opens the layout chart and key scanner",
            "keyboard",
            Arguments::None(LocalAction::Keyboard),
        ),
        entry(
            &["copy"],
            "copies the selection in tab N",
            "copy <n|console>",
            Tab(Copy),
        ),
        entry(
            &["paste"],
            "pastes the clipboard in tab N",
            "paste <n|console>",
            Tab(Paste),
        ),
        entry(
            &["select-all"],
            "selects all text in tab N",
            "select-all <n|console>",
            Tab(SelectAll),
        ),
        entry(
            &["find"],
            "opens search in tab N",
            "find <n|console>",
            Tab(Find),
        ),
        entry(
            &["mark"],
            "starts keyboard selection in tab N",
            "mark <n|console>",
            Tab(Mark),
        ),
        entry(
            &["clear-tab"],
            "clears the display in tab N",
            "clear-tab <n|console>",
            Tab(Clear),
        ),
        entry(
            &["open-link"],
            "opens a web link through tab N",
            "open-link <n|console> <url>",
            Link(OpenLink),
        ),
        entry(
            &["reveal-link"],
            "reveals a file through tab N",
            "reveal-link <n|console> <file-url>",
            Link(RevealLink),
        ),
        entry(
            &["osc52"],
            "allows or blocks clipboard writes from tab N",
            "osc52 <n|console> on|off",
            Choice(OSC52),
        ),
        entry(
            &["zoom"],
            "changes the font size in tab N",
            "zoom <n|console> in|out|reset",
            Choice(ZOOM),
        ),
        entry(
            &["scroll"],
            "moves through history in tab N",
            "scroll <n|console> up|down|page-up|page-down|top|bottom",
            Choice(SCROLL),
        ),
    ]
    .into_iter()
}

/// Local shorthand for the editor. The wire requires an explicit list or set path.
pub fn current_scheme() -> impl Command {
    Builtin(
        Help {
            name: &["scheme"],
            help: "the scheme behind the text: list, set NAME, or set none",
            usage: "scheme [list|set NAME|none]",
            rating: Rating::Query,
        },
        scheme_current,
    )
}

pub fn format_help(entry: &Help) -> String {
    format!("{:<11} {}", entry.name.join(" "), entry.help)
}

/// The one text `help COMMAND` and `COMMAND --help` both print.
pub fn describe(entry: &Help) -> String {
    format!("{}  {}", entry.usage, entry.help)
}

fn line(out: &mut dyn Output, text: &str) -> Result {
    out.stdout(format!("{text}\n").as_bytes())?;
    Ok(Status::Done)
}

/// A refusal of an allowed shape (unknown name, missing tab, host refusal): one stderr line.
fn error(out: &mut dyn Output, status: Status, text: &str) -> Result {
    out.stderr(format!("{text}\n").as_bytes())?;
    Ok(status)
}

fn help(ctx: &mut dyn Context, args: &[String], out: &mut dyn Output) -> Result {
    let entries = ctx.command_help();
    if args.is_empty() {
        for entry in &entries {
            line(out, &format_help(entry))?;
        }
        return Ok(Status::Done);
    }
    let wanted = args.join(" ");
    if let Some(entry) = entries.iter().find(|e| e.name.join(" ") == wanted) {
        return line(out, &describe(entry));
    }
    let mut names: Vec<&str> = entries.iter().map(|e| e.name[0]).collect();
    names.dedup();
    error(
        out,
        Status::Usage,
        &format!(
            "help: no such command: {}; commands: {}",
            shown(&wanted),
            names.join(", ")
        ),
    )
}

fn backend(ctx: &mut dyn Context, args: &[String], out: &mut dyn Output) -> Result {
    if !args.is_empty() {
        return wrong();
    }
    line(out, &ctx.backend_text())
}

fn version(ctx: &mut dyn Context, args: &[String], out: &mut dyn Output) -> Result {
    if !args.is_empty() {
        return wrong();
    }
    line(out, &format!("Liminal 修 {}", ctx.version()))
}

pub fn unsafe_char(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{061c}' | '\u{200e}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

fn valid_title(text: &str) -> bool {
    !text.trim().is_empty() && text.len() <= 1024 && !text.chars().any(unsafe_char)
}

fn title(ctx: &mut dyn Context, args: &[String], _: &mut dyn Output) -> Result {
    let text = args.join(" ");
    if !valid_title(&text) {
        return wrong();
    }
    ctx.set_title(&text);
    Ok(Status::Done)
}

fn times(ctx: &mut dyn Context, args: &[String], _: &mut dyn Output) -> Result {
    match args {
        [arg] if matches!(arg.as_str(), "on" | "off") => ctx.set_times(arg == "on"),
        _ => return wrong(),
    }
    Ok(Status::Done)
}

const TAB_USAGE: &str = "tab [list|<n>|next|prev|new [<url>]|close [<n>]|rename <n> <title>]";

pub const PROFILE_USAGE: &str =
    "profile list|show <name>|set <name> <field> <value>|new <name> [<url>]|delete <name>";

/// Reached only when no `profile VERB` entry matched the words.
fn profile_verb(_: &mut dyn Context, args: &[String], _: &mut dyn Output) -> Result {
    match args.first() {
        // Refusals never echo a wire argument.
        Some(_) => wrong_because("unknown verb; say list, show, set, new or delete".into()),
        None => wrong(),
    }
}

fn profile(ctx: &mut dyn Context, verb: &str, args: &[String], out: &mut dyn Output) -> Result {
    let Some(request) = ProfileRequest::parse(verb, args) else {
        return wrong();
    };
    match ctx.profile(request) {
        Ok(text) => line(out, &text),
        Err(reason) => error(out, Status::Refused, reason),
    }
}

/// Both aliases share the same argument shape with the command server's
/// opening limit. The returned text still needs the session URL resolver.
pub fn session_address<'a>(name: &[&str], args: &'a [String]) -> Option<&'a str> {
    let address = match (name, args) {
        (["open"], [url]) => url,
        (["tab"], [verb, url]) if verb == "new" => url,
        _ => return None,
    };
    (!address.trim().is_empty()).then_some(address)
}

fn request(ctx: &mut dyn Context, action: TabRequest, out: &mut dyn Output) -> Result {
    if ctx.request_tab(action) {
        Ok(Status::Done)
    } else {
        error(out, Status::Refused, "tab request unavailable")
    }
}

fn open(ctx: &mut dyn Context, args: &[String], out: &mut dyn Output) -> Result {
    match session_address(&["open"], args) {
        Some(url) => request(ctx, TabRequest::Open(url.into()), out),
        None => wrong(),
    }
}

pub(crate) fn number(word: &str) -> Option<usize> {
    if !word.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    word.parse().ok()
}

/// A tab by its number, or the console by its own, [`CONSOLE`], or by its name.
pub(crate) fn terminal(word: &str) -> Option<usize> {
    if word == CONSOLE_NAME {
        Some(CONSOLE)
    } else {
        number(word)
    }
}

/// To what has no tab: the console and Xiu's own command line.
fn go(ctx: &mut dyn Context, args: &[String], out: &mut dyn Output, to: TabRequest) -> Result {
    if !args.is_empty() {
        return wrong();
    }
    request(ctx, to, out)
}

pub(crate) const TAB_VERBS: [&str; 6] = ["list", "next", "prev", "new", "close", "rename"];

/// The console stands first, as 0. The tabs are counted from one.
fn tab_list(ctx: &mut dyn Context, out: &mut dyn Output) -> Result {
    let console = ctx.console().map(|info| (CONSOLE, info));
    let tabs = ctx.tabs().iter().enumerate();
    let tabs = tabs.map(|(i, info)| (i + 1, info));
    for (number, info) in console.into_iter().chain(tabs) {
        line(
            out,
            &format!(
                "{number}  {}  {}  {}",
                shown(&info.title),
                shown(&info.url),
                info.state
            ),
        )?;
    }
    if ctx.tabs().is_empty() {
        line(out, "no tabs")?;
    }
    Ok(Status::Done)
}

fn tab(ctx: &mut dyn Context, args: &[String], out: &mut dyn Output) -> Result {
    use TabRequest::*;
    let action = match args {
        [] => return tab_list(ctx, out),
        [verb] if verb == "list" => return tab_list(ctx, out),
        [verb, ..]
            if verb.starts_with(char::is_alphabetic) && !TAB_VERBS.contains(&verb.as_str()) =>
        {
            return wrong_because(
                "unknown verb; say list, next, prev, new, close, rename or a tab number".into(),
            );
        }
        [arg] if arg == "next" => Some(Next),
        [arg] if arg == "prev" => Some(Prev),
        [arg] if arg == "close" => Some(Close(None)),
        [arg] if arg == "new" => Some(New),
        [arg] => number(arg).map(Select),
        [verb, n] if verb == "close" => number(n).map(|n| Close(Some(n))),
        [verb, n, words @ ..] if verb == "rename" => {
            let title = words.join(" ");
            number(n)
                .filter(|_| valid_title(&title))
                .map(|n| Rename(n, title))
        }
        _ => session_address(&["tab"], args).map(|url| Open(url.into())),
    };
    let Some(action) = action else {
        return wrong();
    };
    if action == Close(Some(CONSOLE)) {
        let why = "tab: 0 is the console, which stays as long as the window";
        return error(out, Status::Refused, why);
    }
    // An empty snapshot means the host has not reported its tabs; it checks the number itself.
    let open = ctx.tabs().len();
    if let Select(n) | Close(Some(n)) | Rename(n, _) = action
        && open > 0
        && n > open
    {
        let tabs = if open == 1 { "tab" } else { "tabs" };
        return error(
            out,
            Status::Refused,
            &format!("tab: no tab {n} ({open} {tabs} open)"),
        );
    }
    request(ctx, action, out)
}

fn scene(ctx: &mut dyn Context, args: &[String], _: &mut dyn Output) -> Result {
    // The scene model's refusal text is its usage, which this entry already holds.
    match ctx.reset_scene(args) {
        Ok(()) => Ok(Status::Done),
        Err(_) => wrong(),
    }
}

fn mystify(ctx: &mut dyn Context, args: &[String], out: &mut dyn Output) -> Result {
    let on = match args {
        [] => !ctx.mystify(),
        [arg] if arg == "on" => true,
        [arg] if arg == "off" => false,
        _ => return wrong(),
    };
    ctx.set_mystify(on);
    line(out, if on { "mystify: on" } else { "mystify: off" })
}

fn overlay(ctx: &mut dyn Context, args: &[String], out: &mut dyn Output) -> Result {
    let on = match args {
        [] => !ctx.overlay(),
        [arg] if arg == "toggle" => !ctx.overlay(),
        [arg] if arg == "on" => true,
        [arg] if arg == "off" => false,
        _ => return wrong(),
    };
    ctx.set_overlay(on);
    line(out, if on { "overlay: on" } else { "overlay: off" })
}

pub(crate) const ROW_VERBS: [&str; 3] = ["set", "colours", "at"];
const ROW_USAGE: &str = "row [set NAME...|none] | [colours NAME] | [at bottom|top]";

/// The right side of the row of tabs is a list of plug-ins by name, in their order.
fn row(ctx: &mut dyn Context, args: &[String], out: &mut dyn Output) -> Result {
    match args {
        [] => {}
        [verb, names @ ..] if verb == "set" && !names.is_empty() => {
            let none = matches!(names, [only] if only == "none");
            if !ctx.set_row(if none { &[] } else { names }) {
                let known = ctx.row_plugins();
                let why = match names.iter().find(|name| !known.contains(name)) {
                    Some(unknown) => format!(
                        "row: no plug-in called {} (there are: {})",
                        shown(unknown),
                        known.join(", ")
                    ),
                    None => "row: a plug-in can stand there once".into(),
                };
                return error(out, Status::Failed, &why);
            }
        }
        [verb, name] if verb == "colours" => {
            if !ctx.set_row_colours(name) {
                return error(
                    out,
                    Status::Failed,
                    &format!(
                        "row: no colours called {} (there are: {})",
                        shown(name),
                        ctx.row_colour_sets().join(", ")
                    ),
                );
            }
        }
        [verb, place] if verb == "at" => {
            if !ctx.set_row_at(place) {
                return error(
                    out,
                    Status::Failed,
                    &format!(
                        "row: no place called {} (there are: bottom, top)",
                        shown(place)
                    ),
                );
            }
        }
        _ => return wrong(),
    }
    let plugins = match ctx.row() {
        [] => "none".into(),
        plugins => plugins.join(" "),
    };
    line(
        out,
        &format!(
            "row: {plugins} (at: {}, colours: {})",
            ctx.row_at(),
            ctx.row_colours()
        ),
    )
}

const RIGHT_CLICK_USAGE: &str = "right-click [menu|program]";

fn right_click(ctx: &mut dyn Context, args: &[String], out: &mut dyn Output) -> Result {
    match args {
        [] => {}
        [to] if ctx.set_right_click(to) => {}
        _ => return wrong(),
    }
    line(out, &format!("right-click: {}", ctx.right_click()))
}

const NEW_TABS_USAGE: &str = "new-tabs [page|default]";

fn new_tabs(ctx: &mut dyn Context, args: &[String], out: &mut dyn Output) -> Result {
    match args {
        [] => {}
        [to] if ctx.set_new_tabs(to) => {}
        _ => return wrong(),
    }
    line(out, &format!("new-tabs: {}", ctx.new_tabs()))
}

const RECENT_USAGE: &str = "recent [on|off|clear]";

fn recent(ctx: &mut dyn Context, args: &[String], out: &mut dyn Output) -> Result {
    match args {
        [] => {}
        [arg] if arg == "on" => ctx.set_recent(true),
        [arg] if arg == "off" => ctx.set_recent(false),
        [arg] if arg == "clear" => ctx.clear_recent(),
        _ => return wrong(),
    }
    match ctx.recent() {
        Some(kept) => line(out, &format!("recent: on ({kept} kept)")),
        None => line(out, "recent: off"),
    }
}

const FRAMES_USAGE: &str = "frames [on|off]";

fn frames(ctx: &mut dyn Context, args: &[String], out: &mut dyn Output) -> Result {
    match args {
        [] => {}
        [arg] if arg == "on" => ctx.set_frames(true),
        [arg] if arg == "off" => ctx.set_frames(false),
        _ => return wrong(),
    }
    let on = ctx.frames();
    line(out, if on { "frames: on" } else { "frames: off" })
}

pub(crate) const OPACITY_VERBS: [&str; 2] = ["cells", "blur"];
const OPACITY_USAGE: &str = "opacity [30-100] | [cells on|off] | [blur on|off]";

/// The window's ground in percent (100 is solid), and the two that go with it: whether cells
/// with a colour of their own are let through too, and whether what is behind is blurred. What
/// the system cannot do is said after the setting, which is kept as given.
fn opacity(ctx: &mut dyn Context, args: &[String], out: &mut dyn Output) -> Result {
    let mut wanted = ctx.opacity();
    let switch = |word: &str| match word {
        "on" => Some(true),
        "off" => Some(false),
        _ => None,
    };
    match args {
        [] => {}
        [percent] if percent.bytes().all(|b| b.is_ascii_digit()) && !percent.is_empty() => {
            let percent = percent
                .parse()
                .ok()
                .filter(|p| crate::Opacity::in_range(*p));
            let Some(percent) = percent else {
                return error(
                    out,
                    Status::Failed,
                    "opacity: from 30 to 100 percent (100 is solid)",
                );
            };
            wanted.percent = percent;
        }
        [what, word] if what == "cells" || what == "blur" => {
            let Some(on) = switch(word) else {
                return wrong();
            };
            if what == "cells" {
                wanted.cells = on;
            } else {
                wanted.blur = on;
            }
        }
        _ => return wrong(),
    }
    if wanted != ctx.opacity() && !ctx.set_opacity(wanted) {
        return error(out, Status::Failed, "opacity: not set");
    }
    let is = ctx.opacity();
    let word = |on| if on { "on" } else { "off" };
    let mut text = format!(
        "opacity: {} % (cells: {}, blur: {})",
        is.percent,
        word(is.cells),
        word(is.blur)
    );
    let (solid, sharp) = ctx.opacity_limits();
    if let Some(why) = solid.filter(|_| is.percent < 100 || ctx.see_through_profile()) {
        text.push_str(&format!("\nthe window stays solid: {why}"));
    }
    if let Some(why) = sharp.filter(|_| is.blur) {
        text.push_str(&format!("\nnothing is blurred: {why}"));
    }
    line(out, &text)
}

fn scheme_list(ctx: &mut dyn Context, args: &[String], out: &mut dyn Output) -> Result {
    if !args.is_empty() {
        return wrong();
    }
    if ctx.schemes().is_empty() {
        return line(out, "no schemes: nothing is drawn behind the text");
    }
    let width = ctx
        .schemes()
        .iter()
        .map(|(name, _)| name.len())
        .fold("none".len(), usize::max);
    let mark = if ctx.active_scheme().is_none() {
        '*'
    } else {
        ' '
    };
    line(out, &format!("{mark} {:<width$}  {DEFAULT_MARK}", "none"))?;
    for (name, what) in ctx.schemes() {
        let mark = if ctx.active_scheme() == Some(name.as_str()) {
            '*'
        } else {
            ' '
        };
        line(out, &format!("{mark} {name:<width$}  {what}"))?;
    }
    Ok(Status::Done)
}

fn scheme_set(ctx: &mut dyn Context, args: &[String], out: &mut dyn Output) -> Result {
    let [name] = args else {
        return wrong();
    };
    if !ctx.set_scheme(name) {
        return error(
            out,
            Status::Failed,
            &format!(
                "scheme: no scheme called {} (scheme list lists them)",
                shown(name)
            ),
        );
    }
    scheme_current(ctx, &[], out)
}

fn scheme_current(ctx: &mut dyn Context, args: &[String], out: &mut dyn Output) -> Result {
    if !args.is_empty() {
        return wrong_because("unknown verb; say list or set".into());
    }
    let off = if ctx.mystify() {
        ""
    } else {
        " (the animation is off: mystify on shows it)"
    };
    match ctx.active_scheme() {
        Some(name) => line(out, &format!("scheme: {name}{off}")),
        None if ctx.schemes().is_empty() => line(out, "scheme: none (this Xiu has no schemes)"),
        None => line(out, "scheme: none"),
    }
}
