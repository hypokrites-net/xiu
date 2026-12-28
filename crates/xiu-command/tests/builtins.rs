//! Every builtin against the same argument shapes: nothing, --help, valid, wrong count,
//! bad value and unsafe characters. A fake window records what each one changed.

use xiu_command::{
    Command, Context, Help, Opacity, Output, OutputClosed, ProfileRequest, Rating, RegisterError,
    Registry, Status, TabInfo, TabRequest, Where, builtins, current_scheme, describe,
};

#[derive(Default)]
struct Fake {
    help: Vec<Help>,
    schemes: Vec<(String, String)>,
    active: Option<String>,
    mystify: bool,
    overlay: bool,
    title: Option<String>,
    times: Option<bool>,
    tabs: Vec<TabInfo>,
    console: Option<TabInfo>,
    requests: Vec<TabRequest>,
    profiles: Vec<String>,
    scene_resets: usize,
    refuse_tabs: bool,
    row: Vec<String>,
    row_plugins: Vec<String>,
    row_colours: usize,
    row_colour_sets: Vec<String>,
    opacity: Opacity,
    see_through_profile: bool,
    solid: Option<&'static str>,
    sharp: Option<&'static str>,
    row_on_top: bool,
    right_to_program: bool,
    new_is_default: bool,
    recent: Option<usize>,
    frames: bool,
}

impl Fake {
    fn new() -> Self {
        Self {
            help: builtins().help().collect(),
            schemes: vec![
                ("ball".into(), "a ball".into()),
                ("lines".into(), "lines".into()),
            ],
            active: Some("ball".into()),
            row: vec!["load".into(), "host".into()],
            row_plugins: ["load", "date", "time", "host"].map(String::from).into(),
            row_colour_sets: ["classic", "vivid"].map(String::from).into(),
            mystify: true,
            recent: Some(2),
            tabs: (1..=3)
                .map(|i| TabInfo {
                    title: format!("t{i}"),
                    url: "shell://".into(),
                    state: "running",
                })
                .collect(),
            ..Self::default()
        }
    }

    /// Anything a command could have changed, for the Query check.
    fn changes(&self) -> String {
        format!(
            "{:?} {:?} {} {} {:?} {} {:?} {} {} {:?} {:?} {:?} {:?} {}",
            (self.new_is_default, self.recent, self.frames),
            self.opacity,
            self.right_to_program,
            self.row_on_top,
            self.row,
            self.row_colours,
            self.active,
            self.mystify,
            self.overlay,
            self.title,
            self.times,
            self.requests,
            self.profiles,
            self.scene_resets
        )
    }
}

impl Context for Fake {
    fn command_help(&self) -> Vec<Help> {
        self.help.clone()
    }
    fn version(&self) -> &str {
        "9.9.9"
    }
    fn backend_text(&self) -> String {
        "soft on test".into()
    }
    fn schemes(&self) -> &[(String, String)] {
        &self.schemes
    }
    fn active_scheme(&self) -> Option<&str> {
        self.active.as_deref()
    }
    fn set_scheme(&mut self, name: &str) -> bool {
        let found = self
            .schemes
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(n, _)| n.clone());
        let ok = found.is_some();
        if ok {
            self.active = found;
        }
        ok
    }
    fn row(&self) -> &[String] {
        &self.row
    }
    fn row_plugins(&self) -> &[String] {
        &self.row_plugins
    }
    fn set_row(&mut self, plugins: &[String]) -> bool {
        let once = |name| plugins.iter().filter(|other| *other == name).count() == 1;
        let known = plugins
            .iter()
            .all(|name| self.row_plugins.contains(name) && once(name));
        if known {
            self.row = plugins.to_vec();
        }
        known
    }
    fn row_colours(&self) -> &str {
        &self.row_colour_sets[self.row_colours]
    }
    fn row_colour_sets(&self) -> &[String] {
        &self.row_colour_sets
    }
    fn set_row_colours(&mut self, name: &str) -> bool {
        let found = self.row_colour_sets.iter().position(|set| set == name);
        self.row_colours = found.unwrap_or(self.row_colours);
        found.is_some()
    }
    fn opacity(&self) -> Opacity {
        self.opacity
    }
    fn set_opacity(&mut self, opacity: Opacity) -> bool {
        let ok = Opacity::in_range(opacity.percent);
        if ok {
            self.opacity = opacity;
        }
        ok
    }
    fn opacity_limits(&self) -> (Option<&str>, Option<&str>) {
        (self.solid, self.sharp)
    }
    fn see_through_profile(&self) -> bool {
        self.see_through_profile
    }
    fn row_at(&self) -> &str {
        if self.row_on_top { "top" } else { "bottom" }
    }
    fn set_row_at(&mut self, place: &str) -> bool {
        let known = matches!(place, "bottom" | "top");
        if known {
            self.row_on_top = place == "top";
        }
        known
    }
    fn right_click(&self) -> &str {
        if self.right_to_program {
            "program"
        } else {
            "menu"
        }
    }
    fn set_right_click(&mut self, to: &str) -> bool {
        let known = matches!(to, "menu" | "program");
        if known {
            self.right_to_program = to == "program";
        }
        known
    }
    fn new_tabs(&self) -> &str {
        if self.new_is_default {
            "default"
        } else {
            "page"
        }
    }
    fn set_new_tabs(&mut self, to: &str) -> bool {
        let known = matches!(to, "page" | "default");
        if known {
            self.new_is_default = to == "default";
        }
        known
    }
    fn recent(&self) -> Option<usize> {
        self.recent
    }
    fn set_recent(&mut self, on: bool) {
        self.recent = on.then(|| self.recent.unwrap_or(0));
    }
    fn clear_recent(&mut self) {
        self.recent = self.recent.map(|_| 0);
    }
    fn frames(&self) -> bool {
        self.frames
    }
    fn set_frames(&mut self, on: bool) {
        self.frames = on;
    }
    fn mystify(&self) -> bool {
        self.mystify
    }
    fn set_mystify(&mut self, on: bool) {
        self.mystify = on;
    }
    fn overlay(&self) -> bool {
        self.overlay
    }
    fn set_overlay(&mut self, shown: bool) {
        self.overlay = shown;
    }
    fn set_title(&mut self, title: &str) {
        self.title = Some(title.into());
    }
    fn set_times(&mut self, shown: bool) {
        self.times = Some(shown);
    }
    fn tabs(&self) -> &[TabInfo] {
        &self.tabs
    }
    fn console(&self) -> Option<&TabInfo> {
        self.console.as_ref()
    }
    fn request_tab(&mut self, request: TabRequest) -> bool {
        if self.refuse_tabs {
            return false;
        }
        self.requests.push(request);
        true
    }
    fn profile(&mut self, request: ProfileRequest<'_>) -> Result<String, &'static str> {
        match request {
            ProfileRequest::List => Ok("default".into()),
            ProfileRequest::Show("default") => Ok("default shell://".into()),
            ProfileRequest::Show(_) => Err("no such profile"),
            other => {
                self.profiles.push(format!("{other:?}"));
                Ok("saved".into())
            }
        }
    }
    fn reset_scene(&mut self, args: &[String]) -> Result<(), &'static str> {
        match args {
            [reset] if reset == "reset" => {
                self.scene_resets += 1;
                Ok(())
            }
            _ => Err("usage: scene reset"),
        }
    }
}

#[derive(Default)]
struct Out {
    stdout: String,
    stderr: String,
    closed: bool,
}

impl Output for Out {
    fn stdout(&mut self, bytes: &[u8]) -> Result<(), OutputClosed> {
        if self.closed {
            return Err(OutputClosed);
        }
        self.stdout.push_str(std::str::from_utf8(bytes).unwrap());
        Ok(())
    }
    fn stderr(&mut self, bytes: &[u8]) -> Result<(), OutputClosed> {
        if self.closed {
            return Err(OutputClosed);
        }
        self.stderr.push_str(std::str::from_utf8(bytes).unwrap());
        Ok(())
    }
}

fn run_in(registry: &Registry, ctx: &mut Fake, words: &[&str]) -> (Status, Out) {
    let words: Vec<String> = words.iter().map(|w| w.to_string()).collect();
    let (command, args) = registry.lookup(&words).expect("a builtin");
    let mut out = Out::default();
    (command.run(ctx, args, &mut out), out)
}

fn usage(text: &str) -> String {
    format!("usage: {text}\n")
}

const TAB: &str = "tab [list|<n>|next|prev|new [<url>]|close [<n>]|rename <n> <title>]";

#[test]
fn every_builtin_answers_each_argument_shape_with_one_status_and_text() {
    use Status::*;
    // (words, status, stdout, stderr), each channel compared exactly.
    let rows: &[(&[&str], Status, &str, &str)] = &[
        (&["backend"], Done, "soft on test\n", ""),
        (&["backend", "x"], Usage, "", &usage("backend")),
        (&["version"], Done, "Liminal 修 9.9.9\n", ""),
        (&["version", "1", "2"], Usage, "", &usage("version")),
        (
            &["help", "times"],
            Done,
            "times on|off  shows or hides row arrival times in the terminal\n",
            "",
        ),
        (&["mystify"], Done, "mystify: off\n", ""),
        (&["mystify", "on"], Done, "mystify: on\n", ""),
        (
            &["mystify", "sideways"],
            Usage,
            "",
            &usage("mystify [on|off]"),
        ),
        (
            &["mystify", "on", "off"],
            Usage,
            "",
            &usage("mystify [on|off]"),
        ),
        (&["overlay", "toggle"], Done, "overlay: on\n", ""),
        (&["overlay", "off"], Done, "overlay: off\n", ""),
        (
            &["overlay", "up"],
            Usage,
            "",
            &usage("overlay [on|off|toggle]"),
        ),
        (&["scheme", "list", "x"], Usage, "", &usage("scheme list")),
        (
            &["scheme", "set"],
            Usage,
            "",
            &usage("scheme set NAME|none"),
        ),
        (
            &["scheme", "set", "a", "b"],
            Usage,
            "",
            &usage("scheme set NAME|none"),
        ),
        (&["scheme", "set", "LINES"], Done, "scheme: lines\n", ""),
        (
            &["scheme", "set", "nope"],
            Failed,
            "",
            "scheme: no scheme called nope (scheme list lists them)\n",
        ),
        (
            &["scheme", "set", "a\u{1b}[2J"],
            Failed,
            "",
            "scheme: no scheme called a\u{fffd}[2J (scheme list lists them)\n",
        ),
        (&["title"], Usage, "", &usage("title TEXT")),
        (&["title", "  "], Usage, "", &usage("title TEXT")),
        (&["title", "a\u{7}b"], Usage, "", &usage("title TEXT")),
        (&["title", "a\u{202e}b"], Usage, "", &usage("title TEXT")),
        (&["title", "a", "b"], Done, "", ""),
        (&["times"], Usage, "", &usage("times on|off")),
        (&["times", "maybe"], Usage, "", &usage("times on|off")),
        (&["times", "on", "on"], Usage, "", &usage("times on|off")),
        (&["times", "off"], Done, "", ""),
        (&["scene"], Usage, "", &usage("scene reset")),
        (&["scene", "flip"], Usage, "", &usage("scene reset")),
        (&["scene", "reset"], Done, "", ""),
        (
            &["tab"],
            Done,
            "1  t1  shell://  running\n2  t2  shell://  running\n3  t3  shell://  running\n",
            "",
        ),
        (&["tab", "2"], Done, "", ""),
        (&["tab", "4"], Refused, "", "tab: no tab 4 (3 tabs open)\n"),
        (
            &["tab", "close", "9"],
            Refused,
            "",
            "tab: no tab 9 (3 tabs open)\n",
        ),
        (
            &["tab", "rename", "7", "x"],
            Refused,
            "",
            "tab: no tab 7 (3 tabs open)\n",
        ),
        (&["tab", "0"], Done, "", ""),
        (&["tab", "rename", "0", "x"], Done, "", ""),
        (
            &["tab", "close", "0"],
            Refused,
            "",
            "tab: 0 is the console, which stays as long as the window\n",
        ),
        (&["tab", "-1"], Usage, "", &usage(TAB)),
        (&["tab", "99999999999999999999999"], Usage, "", &usage(TAB)),
        (&["tab", "next", "x"], Usage, "", &usage(TAB)),
        (&["tab", "rename", "1", "a\nb"], Usage, "", &usage(TAB)),
        (
            &["tab", "jump"],
            Usage,
            "",
            "tab: unknown verb; say list, next, prev, new, close, rename or a tab number\nusage: tab [list|<n>|next|prev|new [<url>]|close [<n>]|rename <n> <title>]\n",
        ),
        (&["tab", "list", "x"], Usage, "", &usage(TAB)),
        (&["root"], Done, "", ""),
        (&["root", "x"], Usage, "", &usage("root")),
        (&["right-click"], Done, "right-click: menu\n", ""),
        (
            &["right-click", "program"],
            Done,
            "right-click: program\n",
            "",
        ),
        (
            &["right-click", "both"],
            Usage,
            "",
            &usage("right-click [menu|program]"),
        ),
        (&["new-tabs"], Done, "new-tabs: page\n", ""),
        (&["new-tabs", "default"], Done, "new-tabs: default\n", ""),
        (
            &["new-tabs", "both"],
            Usage,
            "",
            &usage("new-tabs [page|default]"),
        ),
        (&["recent"], Done, "recent: on (2 kept)\n", ""),
        (&["recent", "clear"], Done, "recent: on (0 kept)\n", ""),
        (&["recent", "off"], Done, "recent: off\n", ""),
        (
            &["recent", "list"],
            Usage,
            "",
            &usage("recent [on|off|clear]"),
        ),
        // Off at first, and asking for it does not switch it.
        (&["frames"], Done, "frames: off\n", ""),
        (&["frames", "on"], Done, "frames: on\n", ""),
        (&["frames", "off"], Done, "frames: off\n", ""),
        (&["frames", "60"], Usage, "", &usage("frames [on|off]")),
        (&["tab", "new"], Done, "", ""),
        (&["console"], Done, "", ""),
        (&["console", "1"], Usage, "", &usage("console")),
        (&["tab", "new", "shell://"], Done, "", ""),
        (&["open"], Usage, "", &usage("open <url>")),
        (&["open", "  "], Usage, "", &usage("open <url>")),
        (&["open", "a", "b"], Usage, "", &usage("open <url>")),
        (&["open", "shell://"], Done, "", ""),
        (&["profile"], Usage, "", &usage(xiu_command::PROFILE_USAGE)),
        (
            &["profile", "rm", "x"],
            Usage,
            "",
            &format!(
                "profile: unknown verb; say list, show, set, new or delete\n{}",
                usage(xiu_command::PROFILE_USAGE)
            ),
        ),
        (&["profile", "list"], Done, "default\n", ""),
        (&["profile", "list", "x"], Usage, "", &usage("profile list")),
        (
            &["profile", "show"],
            Usage,
            "",
            &usage("profile show <name>"),
        ),
        (
            &["profile", "show", "other"],
            Refused,
            "",
            "no such profile\n",
        ),
        (&["profile", "new", "dev"], Done, "saved\n", ""),
        (
            &["profile", "new"],
            Usage,
            "",
            &usage("profile new <name> [<url>]"),
        ),
        (
            &["profile", "delete"],
            Usage,
            "",
            &usage("profile delete <name>"),
        ),
    ];
    let registry = builtins();
    for (words, status, stdout, stderr) in rows {
        let mut ctx = Fake::new();
        let (got, out) = run_in(&registry, &mut ctx, words);
        assert_eq!(
            (got, out.stdout.as_str(), out.stderr.as_str()),
            (*status, *stdout, *stderr),
            "{words:?}"
        );
    }
}

#[test]
fn a_usage_error_never_changes_the_window() {
    let registry = builtins();
    for words in [
        &["mystify", "x"][..],
        &["overlay", "x"],
        &["title", "a\u{0}"],
        &["times", "x"],
        &["tab", "close", "0"],
        &["tab", "4"],
        &["tab", "rename", "1", "\u{2066}"],
        &["open", ""],
        &["scheme", "set", "nope"],
        &["profile", "set", "a"],
        &["scene", "x"],
    ] {
        let mut ctx = Fake::new();
        let before = ctx.changes();
        let (status, out) = run_in(&registry, &mut ctx, words);
        assert_ne!(status, Status::Done, "{words:?}");
        assert!(out.stdout.is_empty(), "{words:?}");
        assert_eq!(ctx.changes(), before, "{words:?}");
    }
}

#[test]
fn help_command_and_dash_dash_help_print_the_same_text_for_every_entry() {
    let registry = builtins();
    for entry in registry.help() {
        let name: Vec<&str> = entry.name.to_vec();
        let mut ctx = Fake::new();
        let (status, by_help) = run_in(&registry, &mut ctx, &[&["help"], &name[..]].concat());
        assert_eq!(status, Status::Done);
        for flag in ["--help", "-h"] {
            let mut ctx = Fake::new();
            let before = ctx.changes();
            let (status, flagged) = run_in(&registry, &mut ctx, &[&name[..], &[flag]].concat());
            assert_eq!(status, Status::Done, "{name:?} {flag}");
            assert_eq!(flagged.stdout, by_help.stdout, "{name:?} {flag}");
            assert_eq!(flagged.stdout, format!("{}\n", describe(&entry)));
            assert_eq!(ctx.changes(), before, "{name:?} {flag} changed the window");
        }
    }
    let mut out = Out::default();
    let status = current_scheme().run(&mut Fake::new(), &["--help".into()], &mut out);
    assert_eq!(status, Status::Done);
    assert!(out.stdout.starts_with("scheme [list|set NAME|none]  "));
}

#[test]
fn help_for_an_unknown_command_lists_the_valid_ones_without_echoing_controls() {
    let registry = builtins();
    let (status, out) = run_in(&registry, &mut Fake::new(), &["help", "zap\u{1b}"]);
    assert_eq!(status, Status::Usage);
    assert_eq!(
        out.stderr,
        "help: no such command: zap\u{fffd}; commands: backend, console, frames, help, mystify, new-tabs, opacity, \
         open, overlay, profile, recent, right-click, root, row, scene, scheme, tab, times, title, version\n"
    );
}

#[test]
fn the_local_scheme_shorthand_shares_the_usage_path() {
    let mut out = Out::default();
    let status = current_scheme().run(&mut Fake::new(), &["sideways".into()], &mut out);
    assert_eq!(status, Status::Usage);
    assert_eq!(
        out.stderr,
        "scheme: unknown verb; say list or set\nusage: scheme [list|set NAME|none]\n"
    );
    let mut out = Out::default();
    assert_eq!(
        current_scheme().run(&mut Fake::new(), &[], &mut out),
        Status::Done
    );
    assert_eq!(out.stdout, "scheme: ball\n");
}

#[test]
fn the_console_is_listed_as_0_before_the_tabs_and_is_gone_to_by_number_and_name() {
    let registry = builtins();
    let mut ctx = Fake::new();
    ctx.console = Some(TabInfo {
        title: "default".into(),
        url: "shell://".into(),
        state: "running",
    });
    ctx.tabs.truncate(1);
    for words in [&["tab"][..], &["tab", "list"]] {
        let (status, out) = run_in(&registry, &mut ctx, words);
        assert_eq!(status, Status::Done);
        assert_eq!(
            out.stdout,
            "0  default  shell://  running\n1  t1  shell://  running\n"
        );
    }
    ctx.tabs.clear();
    let (_, out) = run_in(&registry, &mut ctx, &["tab", "list"]);
    assert_eq!(out.stdout, "0  default  shell://  running\nno tabs\n");
    let close = run_in(&registry, &mut ctx, &["tab", "close", "0"]).0;
    assert_eq!(close, Status::Refused);
    assert!(ctx.requests.is_empty());
    for words in [&["tab", "0"][..], &["console"], &["root"], &["tab", "new"]] {
        assert_eq!(run_in(&registry, &mut ctx, words).0, Status::Done);
    }
    let expected = [
        TabRequest::Select(xiu_command::CONSOLE),
        TabRequest::Console,
        TabRequest::Root,
        TabRequest::New,
    ];
    assert_eq!(ctx.requests, expected);
}

#[test]
fn an_empty_tab_snapshot_leaves_the_number_to_the_host() {
    let registry = builtins();
    let mut ctx = Fake::new();
    ctx.tabs.clear();
    assert_eq!(run_in(&registry, &mut ctx, &["tab", "12"]).0, Status::Done);
    assert_eq!(ctx.requests, [TabRequest::Select(12)]);
    ctx.refuse_tabs = true;
    let (status, out) = run_in(&registry, &mut ctx, &["tab", "next"]);
    assert_eq!(
        (status, out.stderr.as_str()),
        (Status::Refused, "tab request unavailable\n")
    );
}

#[test]
fn a_closed_output_fails_instead_of_reporting_success() {
    let registry = builtins();
    for words in [&["version"][..], &["version", "x"], &["tab", "--help"]] {
        let words: Vec<String> = words.iter().map(|w| w.to_string()).collect();
        let (command, args) = registry.lookup(&words).unwrap();
        let mut out = Out {
            closed: true,
            ..Out::default()
        };
        assert_eq!(
            command.run(&mut Fake::new(), args, &mut out),
            Status::Failed
        );
    }
}

// Registry checks.

#[test]
fn builtin_names_are_unique_and_none_hides_another() {
    let entries: Vec<Help> = builtins().help().collect();
    let mut names: Vec<String> = entries.iter().map(|e| e.name.join(" ")).collect();
    let count = names.len();
    names.sort();
    names.dedup();
    assert_eq!(names.len(), count);
    // The editor's shorthand is the only alias and it never enters the window registry.
    assert!(!names.contains(&"scheme".to_owned()));
    let mut registry = builtins();
    for entry in entries {
        assert_eq!(
            registry.register(Probe(entry, Where::UiThread)),
            Err(RegisterError::DuplicateName)
        );
    }
}

#[test]
fn every_builtin_has_one_line_help_and_a_usage_that_begins_with_its_name() {
    for entry in builtins().help() {
        let name = entry.name.join(" ");
        assert!(!entry.help.trim().is_empty(), "{name}");
        assert!(!entry.help.contains('\n'), "{name}");
        assert!(
            entry.usage == name || entry.usage.starts_with(&format!("{name} ")),
            "{name}: {}",
            entry.usage
        );
    }
}

#[test]
fn every_builtin_runs_on_the_ui_thread_and_queries_change_nothing() {
    let registry = builtins();
    for entry in registry.help() {
        let words: Vec<String> = entry.name.iter().map(|w| w.to_string()).collect();
        let (command, _) = registry.lookup(&words).unwrap();
        assert_eq!(command.runs_on(), Where::UiThread, "{words:?}");
        assert_eq!(command.rating(), entry.rating);
        assert_ne!(entry.rating, Rating::Log, "no builtin needs the log rating");
        if entry.rating == Rating::Query {
            let mut ctx = Fake::new();
            let before = ctx.changes();
            command.run(&mut ctx, &[], &mut Out::default());
            assert_eq!(
                ctx.changes(),
                before,
                "{words:?} is a Query but changed the window"
            );
        }
    }
}

#[test]
fn registration_refuses_missing_help_and_a_usage_not_naming_the_command() {
    let entry = |help: &'static str, usage: &'static str| {
        Probe(
            Help {
                name: &["probe", "it"],
                help,
                usage,
                rating: Rating::Query,
            },
            Where::Worker,
        )
    };
    let mut registry = Registry::default();
    assert_eq!(
        registry.register(entry("", "probe it")),
        Err(RegisterError::MissingHelp)
    );
    assert_eq!(
        registry.register(entry("two\nlines", "probe it")),
        Err(RegisterError::MissingHelp)
    );
    assert_eq!(
        registry.register(entry("ok", "")),
        Err(RegisterError::InvalidUsage)
    );
    assert_eq!(
        registry.register(entry("ok", "probe")),
        Err(RegisterError::InvalidUsage)
    );
    assert_eq!(
        registry.register(entry("ok", "probe itself")),
        Err(RegisterError::InvalidUsage)
    );
    assert_eq!(
        registry.register(entry("ok", "probe it\nmore")),
        Err(RegisterError::InvalidUsage)
    );
    assert_eq!(registry.register(entry("ok", "probe it")), Ok(()));
    assert_eq!(
        registry.register(entry("ok", "probe it [x]")),
        Err(RegisterError::DuplicateName)
    );
}

struct Probe(Help, Where);

impl Command for Probe {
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
        self.1
    }
    fn run(&self, _: &mut dyn Context, _: &[String], _: &mut dyn Output) -> Status {
        Status::Done
    }
}

#[test]
fn row_shows_sets_and_refuses_plug_ins_and_colours_by_name() {
    let registry = builtins();
    let mut ctx = Fake::new();
    let run = |ctx: &mut Fake, words: &[&str]| {
        let (status, out) = run_in(&registry, ctx, words);
        (status, out.stdout, out.stderr)
    };
    let done = |text: &str| (Status::Done, format!("{text}\n"), String::new());
    let failed = |text: &str| (Status::Failed, String::new(), format!("{text}\n"));
    assert_eq!(
        run(&mut ctx, &["row"]),
        done("row: load host (at: bottom, colours: classic)")
    );
    assert_eq!(
        run(&mut ctx, &["row", "set", "time", "date"]),
        done("row: time date (at: bottom, colours: classic)")
    );
    assert_eq!(ctx.row, ["time", "date"]);
    // A name that no plug-in has is refused whole, with the names there are, and without its control characters.
    assert_eq!(
        run(&mut ctx, &["row", "set", "host", "weather\u{1b}"]),
        failed("row: no plug-in called weather\u{fffd} (there are: load, date, time, host)")
    );
    assert_eq!(
        run(&mut ctx, &["row", "set", "host", "time", "host"]),
        failed("row: a plug-in can stand there once")
    );
    assert_eq!(ctx.row, ["time", "date"]);
    assert_eq!(
        run(&mut ctx, &["row", "colours", "vivid"]),
        done("row: time date (at: bottom, colours: vivid)")
    );
    assert_eq!(
        run(&mut ctx, &["row", "colours", "neon"]),
        failed("row: no colours called neon (there are: classic, vivid)")
    );
    assert_eq!(ctx.row_colours, 1);
    assert_eq!(
        run(&mut ctx, &["row", "at", "top"]),
        done("row: time date (at: top, colours: vivid)")
    );
    assert_eq!(
        run(&mut ctx, &["row", "at", "left"]),
        failed("row: no place called left (there are: bottom, top)")
    );
    assert!(ctx.row_on_top);
    // An empty right side is asked for by name.
    assert_eq!(
        run(&mut ctx, &["row", "set", "none"]),
        done("row: none (at: top, colours: vivid)")
    );
    assert!(ctx.row.is_empty());
    for wrong in [
        &["row", "set"][..],
        &["row", "colours"],
        &["row", "colours", "vivid", "classic"],
        &["row", "at"],
        &["row", "at", "top", "bottom"],
        &["row", "paint"],
        &["row", "load"],
    ] {
        let usage = usage("row [set NAME...|none] | [colours NAME] | [at bottom|top]");
        assert_eq!(run(&mut ctx, wrong), (Status::Usage, String::new(), usage));
    }
    assert!(ctx.row.is_empty() && ctx.row_colours == 1);
}

#[test]
fn opacity_shows_sets_and_says_what_the_system_cannot_do() {
    let registry = builtins();
    let mut ctx = Fake::new();
    let run = |ctx: &mut Fake, words: &[&str]| {
        let (status, out) = run_in(&registry, ctx, words);
        (status, out.stdout, out.stderr)
    };
    let done = |text: &str| (Status::Done, format!("{text}\n"), String::new());
    // solid at the start, and nothing to say about it even where it could not be otherwise
    ctx.solid = Some("no compositor runs");
    ctx.sharp = Some("not offered here");
    assert_eq!(
        run(&mut ctx, &["opacity"]),
        done("opacity: 100 % (cells: off, blur: off)")
    );
    // unless a profile asks for it
    ctx.see_through_profile = true;
    assert_eq!(
        run(&mut ctx, &["opacity"]),
        done("opacity: 100 % (cells: off, blur: off)\nthe window stays solid: no compositor runs")
    );
    ctx.see_through_profile = false;
    assert_eq!(
        run(&mut ctx, &["opacity", "70"]),
        done("opacity: 70 % (cells: off, blur: off)\nthe window stays solid: no compositor runs")
    );
    ctx.solid = None;
    assert_eq!(
        run(&mut ctx, &["opacity", "cells", "on"]),
        done("opacity: 70 % (cells: on, blur: off)")
    );
    assert_eq!(
        run(&mut ctx, &["opacity", "blur", "on"]),
        done("opacity: 70 % (cells: on, blur: on)\nnothing is blurred: not offered here")
    );
    ctx.sharp = None;
    assert_eq!(
        run(&mut ctx, &["opacity", "cells", "off"]),
        done("opacity: 70 % (cells: off, blur: on)")
    );
    let kept = ctx.opacity;
    for bad in ["0", "29", "101", "256", "99999999999"] {
        assert_eq!(
            run(&mut ctx, &["opacity", bad]),
            (
                Status::Failed,
                String::new(),
                "opacity: from 30 to 100 percent (100 is solid)\n".into()
            ),
            "{bad}"
        );
    }
    for wrong in [
        &["opacity", "half"][..],
        &["opacity", ""],
        &["opacity", "-50"],
        &["opacity", "50", "60"],
        &["opacity", "cells"],
        &["opacity", "blur", "maybe"],
    ] {
        let usage = usage("opacity [30-100] | [cells on|off] | [blur on|off]");
        assert_eq!(run(&mut ctx, wrong), (Status::Usage, String::new(), usage));
    }
    assert_eq!(ctx.opacity, kept);
    for edge in ["30", "100"] {
        assert_eq!(run(&mut ctx, &["opacity", edge]).0, Status::Done);
    }
}

#[test]
fn an_opacity_goes_in_steps_and_is_kept_as_a_few_words() {
    let at = |percent| Opacity {
        percent,
        ..Opacity::SOLID
    };
    for (from, less, more) in [
        (100, 95, 100),
        (72, 70, 75),
        (70, 65, 75),
        (98, 95, 100),
        (32, 30, 35),
        (30, 30, 35),
    ] {
        assert_eq!(at(from).stepped(false), at(less), "{from}");
        assert_eq!(at(from).stepped(true), at(more), "{from}");
    }
    for percent in [30, 85, 100] {
        for (cells, blur) in [(false, false), (true, false), (false, true), (true, true)] {
            let one = Opacity {
                percent,
                cells,
                blur,
            };
            assert_eq!(Opacity::from_words(&one.words()), Some(one));
            assert_eq!(
                (one.stepped(false).cells, one.stepped(true).blur),
                (cells, blur)
            );
        }
    }
    assert_eq!(at(85).words(), "85");
    for bad in [
        "",
        "29",
        "101",
        "+50",
        "50 ",
        "50 blur cells",
        "50 cells cells",
        "50 glow",
        "cells",
    ] {
        assert_eq!(Opacity::from_words(bad), None, "{bad:?}");
    }
}
