//! Sessions & Preferences uses the same rows, navigation and hit testing as
//! questions. Titles and editor text are data, never parsed as commands.
use super::{Action, Identity, Menu, MenuItem, MenuOutcome, Reserved, Scope};
use crate::controls::RowAt;
use crate::grid::DEFAULT_SIZE;
use crate::line::LineEditor;
use crate::profiles::{Offer, PALETTES, Profiles};
use crate::shell::Shell;
use crate::text::{cells, str_width};
use xiu_command::Context;

#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    Details,
    Profile,
    Font,
    Size,
    LineHeight,
    LetterSpacing,
    Padding,
    Back,
    Name,
    Url,
    Program,
    /// One of the programs found on this computer.
    Offer(u8),
    Args,
    Folder,
    Layout,
    Scheme,
    /// The panel of the see-through window.
    Ground,
    Opacity,
    Cells,
    Blur,
    ProfileOpacity,
    Scrollback,
    Bell,
    Default,
    Startup,
    /// Where the window's row of tabs stands.
    Tabs,
    /// Whose a right click is over a program that takes the mouse.
    RightClick,
    /// What a new tab is.
    NewTabs,
    /// Whether the last sessions are kept.
    Recent,
    /// Whether closing the window asks about the programs in its tabs.
    AskQuit,
    /// The websites that Xiu shows itself.
    Sites,
    Keyboard,
    New,
    Delete,
    Done,
    Save,
    Append,
    Remove,
    Confirm,
    Cancel,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flow {
    Stay,
    Keyboard,
    Close,
}

/// The panels one level below the first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Inner {
    Font,
    Ground,
}

/// See [`Preferences::stage`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Stage {
    editor: Option<u64>,
    details: Option<Inner>,
}

/// What the rows show beside the profiles: where the row of tabs stands, what a right click does, how see-through
/// the window is and what the system does not do of that, and the columns of the longest scheme.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Window {
    row_at: RowAt,
    right_click: crate::controls::RightClick,
    new_tabs: crate::controls::NewTabs,
    recent: bool,
    asks_to_quit: bool,
    /// None in a Xiu without pages, which has no such setting.
    sites: Option<Vec<String>>,
    schemes: usize,
    opacity: xiu_command::Opacity,
    solid: Option<String>,
    sharp: Option<String>,
}

impl Window {
    fn of(shell: &Shell) -> Self {
        let (solid, sharp) = shell.opacity_limits();
        Self {
            row_at: shell.row_at(),
            right_click: shell.right_click(),
            new_tabs: shell.new_tabs(),
            recent: shell.recents().on(),
            asks_to_quit: shell.asks_to_quit(),
            sites: shell.sites().map(|sites| sites.hosts().to_vec()),
            schemes: widest(
                PALETTES
                    .into_iter()
                    .chain(shell.schemes().iter().map(|(name, _)| name.as_str()))
                    .chain([WINDOW]),
            ),
            opacity: Context::opacity(shell),
            solid: solid.map(str::to_owned),
            sharp: sharp.map(str::to_owned),
        }
    }
}

pub struct Preferences {
    pub menu: Menu,
    snapshot: Profiles,
    window: Window,
    selected: String,
    focus: usize,
    /// While inside the selected profile, remember both levels of focus.
    details: Option<(Inner, usize)>,
    edit: Option<(Field, LineEditor)>,
    /// How many editors and questions were opened.
    opened: u64,
    error: Option<&'static str>,
    /// The offers in the rows, while the program is edited.
    offers: Option<Vec<Offer>>,
    /// The panel whose settings were shown last. An editor or a question is none.
    shown: Stage,
}

/// The rows of the offers. No more are shown: a name or a path can be typed.
const OFFERS: [&str; 24] = [
    "profile.offer.1",
    "profile.offer.2",
    "profile.offer.3",
    "profile.offer.4",
    "profile.offer.5",
    "profile.offer.6",
    "profile.offer.7",
    "profile.offer.8",
    "profile.offer.9",
    "profile.offer.10",
    "profile.offer.11",
    "profile.offer.12",
    "profile.offer.13",
    "profile.offer.14",
    "profile.offer.15",
    "profile.offer.16",
    "profile.offer.17",
    "profile.offer.18",
    "profile.offer.19",
    "profile.offer.20",
    "profile.offer.21",
    "profile.offer.22",
    "profile.offer.23",
    "profile.offer.24",
];

fn row(id: &'static str, text: impl Into<String>, field: Field) -> MenuItem {
    MenuItem::new(id, text, Scope::Window, Action::Preference(field))
}

/// A setting: its name in a column of its own, and its value as shown after it and as read.
fn setting(
    id: &'static str,
    name: &'static str,
    shown: impl Into<String>,
    value: impl Into<String>,
    field: Field,
) -> MenuItem {
    let mut item = row(id, format!("{name:<16}{}", shown.into()), field);
    item.spoken.name = Some(name.into());
    item.spoken.value = Some(value.into());
    item
}

/// A setting whose value is shown as it is read.
fn plain(id: &'static str, name: &'static str, value: impl Into<String>, field: Field) -> MenuItem {
    let value = value.into();
    setting(id, name, value.clone(), value, field)
}

/// A setting that the arrows go through. `longest` is the columns of the longest value.
fn cycle(
    id: &'static str,
    name: &'static str,
    value: &str,
    longest: usize,
    after: &str,
    field: Field,
) -> MenuItem {
    MenuItem::with_arrows(id, name, value, longest, after, Action::Preference(field))
}

fn widest<'a>(values: impl IntoIterator<Item = &'a str>) -> usize {
    values.into_iter().map(str_width).max().unwrap_or(0)
}

/// A setting from less to more, which stops at its ends.
fn ends(mut item: MenuItem, less: bool, more: bool) -> MenuItem {
    if let Some(arrows) = &mut item.arrows {
        arrows.ordered = true;
        arrows.less = less;
        arrows.more = more;
    }
    item
}

/// What a profile without a value of its own follows.
const WINDOW: &str = "Window";

fn panel(lines: Vec<String>, rows: Vec<MenuItem>, focus: usize) -> Menu {
    Menu::new(Identity::Reserved(Reserved::Root), lines, rows, focus)
}

fn picker(id: &'static str, profiles: &Profiles, selected: &str, field: Field) -> MenuItem {
    let count = profiles.all().len();
    let longest = widest(profiles.all().iter().map(|p| p.name.as_str()));
    let after = format!("   ({count} available)");
    let mut item = cycle(id, "Profile", selected, longest, &after, field);
    if let Some(arrows) = &mut item.arrows {
        arrows.less = count > 1;
        arrows.more = count > 1;
    }
    item
}

/// A panel that is as wide for every profile as for the one that needs most. `rows` are those of one.
fn for_all(
    lines: Vec<String>,
    profiles: &Profiles,
    selected: &str,
    focus: usize,
    rows: impl Fn(&crate::profiles::Profile) -> Vec<MenuItem>,
) -> Menu {
    let columns = |p| {
        let rows = rows(p);
        rows.iter().map(|r| str_width(&r.row_label())).max()
    };
    let most = profiles.all().iter().filter_map(columns).max();
    let mut menu = panel(lines, rows(profiles.get(selected).unwrap()), focus);
    menu.columns = most.unwrap_or(0);
    menu
}

fn details(profiles: &Profiles, selected: &str, focus: usize, error: Option<&str>) -> Menu {
    use Field::*;
    let lines = vec![
        "Font & size".into(),
        error
            .unwrap_or("Enter changes a setting   ·   Esc goes back")
            .into(),
    ];
    for_all(lines, profiles, selected, focus, |p| {
        let font = p.font.as_deref().unwrap_or("Automatic");
        let size = p.size.map_or_else(
            || format!("{DEFAULT_SIZE} px (default)"),
            |n| format!("{n} px"),
        );
        vec![
            picker("profile.cycle", profiles, &p.name, Profile),
            plain("profile.font", "Font", font, Font),
            plain("profile.size", "Size", size, Size),
            plain(
                "profile.line-height",
                "Line height",
                format!("{}%", p.style.line_height),
                LineHeight,
            ),
            plain(
                "profile.letter-spacing",
                "Letter spacing",
                format!("{} px", p.style.letter_spacing),
                LetterSpacing,
            ),
            plain(
                "profile.padding",
                "Padding",
                format!("{} px", p.style.padding),
                Padding,
            ),
            row("profile.back", "Back", Back),
        ]
    })
}

fn percent(value: Option<u8>) -> String {
    match value {
        None => WINDOW.into(),
        Some(100) => "100 % (solid)".into(),
        Some(n) => format!("{n} %"),
    }
}

/// The see-through window. The second line says why the window stays solid, if it does.
fn ground(
    profiles: &Profiles,
    window: &Window,
    selected: &str,
    focus: usize,
    error: Option<&str>,
) -> Menu {
    use Field::*;
    let Window {
        opacity,
        solid,
        sharp,
        ..
    } = window;
    // The reason stands there at 100 % too: a line that comes and goes would move the rows.
    let line = match (error, solid) {
        (Some(error), _) => error.into(),
        (None, Some(why)) => format!("The window stays solid: {why}"),
        _ => "Left and Right change a value   ·   Esc goes back".into(),
    };
    let on = |on| if on { "On" } else { "Off" };
    let behind = |blur| match sharp {
        Some(why) => format!("{}   ·   {why}", on(blur)),
        None => on(blur).into(),
    };
    let blur = behind(opacity.blur);
    let least = xiu_command::Opacity::LEAST;
    let longest = str_width(&percent(Some(100)));
    let lines = vec!["See-through window".into(), line];
    let mut menu = for_all(lines, profiles, selected, focus, |p| {
        vec![
            ends(
                cycle(
                    "window.opacity",
                    "Opacity",
                    &percent(Some(opacity.percent)),
                    longest,
                    "",
                    Opacity,
                ),
                opacity.percent > least,
                opacity.percent < 100,
            ),
            // The window's own value stands beyond 100 %.
            ends(
                cycle(
                    "profile.opacity",
                    "In this profile",
                    &percent(p.opacity),
                    longest,
                    &format!("   ({})", p.name),
                    ProfileOpacity,
                ),
                p.opacity.is_none_or(|n| n > least),
                p.opacity.is_some(),
            ),
            plain("window.cells", "Coloured cells", on(opacity.cells), Cells)
                .switches("Coloured cells see-through", opacity.cells),
            plain("window.blur", "Blur behind", blur.as_str(), Blur)
                .switches("Blur behind", opacity.blur),
            row("profile.back", "Back", Back),
        ]
    });
    // Nor does the panel change with the switch.
    menu.columns = menu.columns.max(16 + str_width(&behind(false)));
    menu
}

fn main(
    profiles: &Profiles,
    window: &Window,
    selected: &str,
    focus: usize,
    error: Option<&str>,
) -> Menu {
    use Field::*;
    let startup = if profiles.startup().is_empty() {
        "None".into()
    } else {
        profiles.startup().join(", ")
    };
    let standard = |s: &str, fallback: &str| {
        if s.is_empty() {
            fallback.to_owned()
        } else {
            s.to_owned()
        }
    };
    let lines = vec![
        "Sessions & Preferences".into(),
        error
            .unwrap_or("Enter changes a setting   ·   Esc closes")
            .into(),
    ];
    let layouts = widest(xiu_term::layout::Layout::ALL.iter().map(|l| l.label()));
    // A profile may name a scheme that this Xiu does not have.
    let schemes = widest(profiles.all().iter().map(|p| p.scheme.as_str())).max(window.schemes);
    // A long list would make the panel as wide as the window. All of it is in the editor.
    let sites = window.sites.as_ref().map(|hosts| match hosts.as_slice() {
        [] => "None".into(),
        [one] => one.clone(),
        [first, rest @ ..] => format!("{first} and {} more", rest.len()),
    });
    for_all(lines, profiles, selected, focus, |p| {
        let mut rows = vec![
            picker("profile.pick", profiles, &p.name, Details),
            plain("profile.name", "Name", p.name.as_str(), Name),
            plain("profile.url", "Session URL", p.url.as_str(), Url),
            plain(
                "profile.program",
                "Program",
                p.command().unwrap_or_else(|| match p.url.as_str() {
                    "shell://" => "Standard shell".into(),
                    _ => "By the session URL".into(),
                }),
                Program,
            ),
            plain(
                "profile.folder",
                "Starting folder",
                standard(&p.folder, "Home"),
                Folder,
            ),
            cycle(
                "profile.layout",
                "Keyboard layout",
                p.layout.label(),
                layouts,
                "",
                Layout,
            ),
            cycle(
                "profile.scheme",
                "Colour scheme",
                &standard(&p.scheme, WINDOW),
                schemes,
                "",
                Scheme,
            ),
            plain(
                "window.ground",
                "See-through",
                percent(Some(p.opacity.unwrap_or(window.opacity.percent))),
                Ground,
            ),
            plain(
                "profile.scroll",
                "Scrollback",
                format!("{} rows", p.scrollback),
                Scrollback,
            ),
            plain(
                "profile.bell",
                "Bell",
                if p.bell { "On" } else { "Off" },
                Bell,
            )
            .switches("Bell", p.bell),
            plain(
                "profile.default",
                "Default profile",
                if p.name == profiles.default_name() {
                    p.name.clone()
                } else {
                    format!("{}   ·   Set to {}", profiles.default_name(), p.name)
                },
                Default,
            ),
            plain("profile.startup", "Startup tabs", startup.as_str(), Startup),
            cycle(
                "window.tabs",
                "Row of tabs",
                window.row_at.name(),
                widest([RowAt::Bottom, RowAt::Top].map(RowAt::name)),
                "",
                Tabs,
            ),
            cycle(
                "window.right-click",
                "Right click",
                window.right_click.label(),
                widest(crate::controls::RightClick::ALL.map(|to| to.label())),
                "",
                RightClick,
            ),
            cycle(
                "window.new-tabs",
                "New tabs",
                window.new_tabs.label(),
                widest(crate::controls::NewTabs::ALL.map(|to| to.label())),
                "",
                NewTabs,
            ),
            plain(
                "window.recent",
                "Last sessions",
                if window.recent { "Kept" } else { "Not kept" },
                Recent,
            )
            .switches("Last sessions", window.recent),
            // Its name is longer than the column of names, and says all of it.
            plain(
                "window.ask-quit",
                "Ask before quitting while programs run   ",
                if window.asks_to_quit { "On" } else { "Off" },
                AskQuit,
            )
            .switches(
                "Ask before quitting while programs run",
                window.asks_to_quit,
            ),
            plain(
                "profile.keyboard",
                "Keyboard",
                "Layout chart and key scanner",
                Keyboard,
            ),
            row("profile.new", "New profile…", New),
            row("profile.delete", format!("Delete {}…", p.name), Delete),
            row("profile.done", "Done", Done),
        ];
        if let Some(sites) = &sites {
            let at = rows.iter().position(|row| row.id == "profile.keyboard");
            let item = plain("window.sites", "Sites in Xiu", sites.as_str(), Sites);
            rows.insert(at.unwrap_or(rows.len()), item);
        }
        rows
    })
}

impl Preferences {
    pub fn new(shell: &Shell) -> Self {
        let profiles = shell.profiles();
        let selected = profiles.default_name().to_owned();
        let window = Window::of(shell);
        Self {
            menu: main(profiles, &window, &selected, 0, None),
            window,
            snapshot: profiles.clone(),
            selected,
            focus: 0,
            details: None,
            edit: None,
            opened: 0,
            error: None,
            offers: None,
            shown: Stage {
                editor: None,
                details: None,
            },
        }
    }

    /// A read of the kept profiles or another command may have replaced the selection
    /// since this frame was drawn. Never apply a stale confirmation.
    pub fn refresh(&mut self, shell: &Shell) -> bool {
        if &self.snapshot == shell.profiles() {
            self.show_offers(shell);
            // The rows follow the window, as after `row at` or `opacity` in another tab. What is open, typed or
            // asked stays.
            if self.edit.is_none() && self.window != Window::of(shell) {
                let focus = self.menu.focus;
                self.reset(shell);
                self.menu.focus = focus;
            }
            return false;
        }
        self.error = Some("Profiles changed. Review before editing.");
        self.details = None;
        self.reset(shell);
        true
    }

    /// The programs may be found only while the panel is open. What is typed stays.
    fn show_offers(&mut self, shell: &Shell) {
        if !matches!(self.edit, Some((Field::Program, _)))
            || self.offers.as_deref() == shell.offers()
        {
            return;
        }
        let Some(offers) = shell.offers() else { return };
        self.offers = Some(offers.to_vec());
        let focus = self.menu.items[self.menu.focus].id;
        self.menu.items = self.program_rows();
        let at = self.menu.items.iter().position(|i| i.id == focus);
        self.menu.focus = at.unwrap_or(0);
    }

    fn program_rows(&self) -> Vec<MenuItem> {
        use Field::*;
        let mut rows = vec![row("profile.save", "", Save)];
        match &self.offers {
            None => {
                let mut wait = row("profile.offer.1", "Looking for programs", Offer(0));
                wait.enabled = Err("one moment");
                rows.push(wait);
            }
            Some(offers) => {
                let p = self.snapshot.get(&self.selected);
                for (i, (offer, id)) in offers.iter().zip(OFFERS).enumerate() {
                    let on = p.is_some_and(|p| offer.is_of(p));
                    let now = if on { "   ·   now" } else { "" };
                    let label = format!("{}{now}", offer.label);
                    rows.push(row(id, label, Offer(i as u8)));
                }
            }
        }
        rows.push(row("profile.args", "Edit arguments…", Args));
        rows.push(row("profile.apply", "Save", Save));
        rows.push(row("profile.cancel", "Cancel", Cancel));
        rows
    }

    fn reset(&mut self, shell: &Shell) {
        self.snapshot.clone_from(shell.profiles());
        if self.snapshot.get(&self.selected).is_none() {
            self.selected = self.snapshot.default_name().into();
        }
        let top = self.menu.top;
        self.edit = None;
        self.window = Window::of(shell);
        self.menu = match self.details {
            Some((Inner::Font, focus)) => {
                details(&self.snapshot, &self.selected, focus, self.error.take())
            }
            Some((Inner::Ground, focus)) => ground(
                &self.snapshot,
                &self.window,
                &self.selected,
                focus,
                self.error.take(),
            ),
            None => main(
                &self.snapshot,
                &self.window,
                &self.selected,
                self.focus,
                self.error.take(),
            ),
        };
        // The rows stay where they are, as long as it is the same panel.
        self.menu.top = top.filter(|_| self.shown == self.stage());
        self.shown = self.stage();
    }

    /// One less, or one `more`, in the row at `index`, as its arrows say. An arrow that leads
    /// nowhere only takes the focus there. False where the row has none.
    pub fn step(&mut self, shell: &mut Shell, index: usize, more: bool) -> bool {
        let Some(row) = self.menu.items.get(index) else {
            return false;
        };
        let (action, Some(arrows)) = (row.action, &row.arrows) else {
            return false;
        };
        let leads = arrows.leads(more);
        self.menu.focus = index;
        if !leads {
            return true;
        }
        if action == Action::Preference(Field::Details) {
            self.cycle_profile(shell, !more);
        } else {
            self.answer(shell, MenuOutcome::Activate(action), !more);
        }
        true
    }

    /// Arrow keys cycle the picker in either panel. Enter or touch on the
    /// main row opens the profile, where the picker also works by touch.
    pub fn cycle_profile(&mut self, shell: &Shell, reverse: bool) {
        if self.refresh(shell) || self.edit.is_some() {
            return;
        }
        let all = self.snapshot.all();
        let at = all.iter().position(|p| p.name == self.selected).unwrap();
        let step = if reverse { all.len() - 1 } else { 1 };
        self.selected.clone_from(&all[(at + step) % all.len()].name);
        self.focus = 0;
        self.reset(shell);
    }

    /// Shows the settings of the profile `name`, if there is one.
    pub fn choose_profile(&mut self, shell: &Shell, name: &str) {
        self.refresh(shell);
        if self.edit.is_none() && self.snapshot.get(name).is_some() {
            self.selected = name.into();
            self.focus = 0;
            self.reset(shell);
        }
    }

    pub fn editing(&self) -> bool {
        matches!(self.edit, Some((field, _)) if field != Field::Delete)
    }

    /// The line being edited, for reading.
    pub fn line(&self) -> Option<&LineEditor> {
        self.edit
            .as_ref()
            .filter(|(field, _)| *field != Field::Delete)
            .map(|(_, edit)| edit)
    }

    /// Which of the panels is open. The same row id means another thing in each, and each
    /// editor and question is a new one.
    pub fn stage(&self) -> Stage {
        Stage {
            editor: self.edit.as_ref().map(|_| self.opened),
            details: self.details.map(|(inner, _)| inner),
        }
    }

    pub fn editor(&mut self) -> Option<&mut LineEditor> {
        self.edit
            .as_mut()
            .filter(|(field, _)| *field != Field::Delete)
            .map(|(_, edit)| edit)
    }

    pub fn insert(&mut self, text: &str) {
        if let Some(edit) = self.editor() {
            if text.chars().any(char::is_control)
                || edit.text().len() - edit.selection().len() + text.len() > 16384
            {
                self.error = Some("Enter one line within the length limit");
                return;
            }
            edit.insert(text);
            self.error = None;
        }
    }

    /// Keep the caret visible when a path is wider than the panel.
    pub fn show_edit(&mut self, columns: usize) {
        self.show_preedit(columns, "");
    }

    pub fn show_preedit(&mut self, columns: usize, preedit: &str) {
        let Some((field, edit)) = &self.edit else {
            return;
        };
        if *field == Field::Delete {
            return;
        }
        let (left, right) = edit.display_parts();
        let before = format!("{left}{preedit}");
        let start = str_width(&before).saturating_sub(columns.clamp(1, 68) - 1);
        let left: String = cells(&before)
            .skip_while(|(x, _, _)| *x < start)
            .map(|(_, g, _)| g)
            .collect();
        self.menu.items[0].label = format!("{left}|{right}");
        let hint = match field {
            Field::Font => "Enter an available family name. Empty selects automatically.",
            Field::Size => "Enter 8 to 64 px. Empty uses the default.",
            Field::LineHeight => "Enter 100 to 200 percent, or a multiplier from 1.00 to 2.00.",
            Field::LetterSpacing => "Enter 0 to 16 px.",
            Field::Padding => "Enter 0 to 64 px.",
            Field::Startup => "Names in order, separated by commas. Empty uses default.",
            Field::Sites => "Hosts, separated by commas. All other sites open in the browser.",
            Field::Args => "Separate words with spaces. Quote words with spaces. Empty clears.",
            Field::Program => "Choose below, or enter a full path or a name found in PATH.",
            Field::Folder => "Leave empty to start in the home folder.",
            Field::Scrollback => "Enter 0 to 10000 rows.",
            _ => "Enter saves   ·   Esc cancels",
        };
        self.menu.title_lines[1] = self.error.unwrap_or(hint).into();
    }

    fn begin(&mut self, field: Field, value: &str) {
        use Field::*;
        let mut edit = LineEditor::new();
        edit.set(value);
        self.edit = Some((field, edit));
        self.opened += 1;
        let mut rows = vec![row("profile.save", "", Save)];
        if field == Url {
            rows.push(row("profile.args", "Edit startup arguments…", Args));
        }
        if field == Startup {
            rows.push(row(
                "profile.append",
                format!("Append {}", self.selected),
                Append,
            ));
            rows.push(row("profile.remove", "Remove last tab", Remove));
        }
        rows.push(row("profile.apply", "Save", Save));
        rows.push(row("profile.cancel", "Cancel", Cancel));
        if field == Program {
            rows = self.program_rows();
        }
        let label = match field {
            New => "New profile name",
            Name => "Profile name",
            Url => "Session URL",
            Program => "Program",
            Args => "Startup arguments",
            Folder => "Starting folder",
            Font => "Font family",
            Size => "Font size",
            LineHeight => "Line height",
            LetterSpacing => "Letter spacing",
            Padding => "Padding",
            Scrollback => "Scrollback",
            Startup => "Startup tabs",
            Sites => "Sites that Xiu shows in a tab",
            _ => unreachable!(),
        };
        self.menu = panel(vec![label.into(), String::new()], rows, 0);
        self.show_edit(68);
    }

    pub fn answer(&mut self, shell: &mut Shell, outcome: MenuOutcome, reverse: bool) -> Flow {
        use Field::*;
        if self.refresh(shell) {
            return Flow::Stay;
        }
        let field = match outcome {
            MenuOutcome::Back if self.edit.is_some() => Cancel,
            MenuOutcome::Back if self.details.is_some() => Back,
            MenuOutcome::Back => Done,
            MenuOutcome::Activate(action @ Action::Preference(field))
                if self
                    .menu
                    .items
                    .iter()
                    .any(|row| row.action == action && row.enabled.is_ok()) =>
            {
                field
            }
            _ => return Flow::Stay,
        };
        if self.edit.is_none() {
            if let Some((_, focus)) = &mut self.details {
                *focus = self.menu.focus;
            } else {
                self.focus = self.menu.focus;
            }
        }
        let name = &self.selected;
        let p = self.snapshot.get(name).unwrap();
        let next = |i: usize, n: usize| {
            if reverse {
                (i + n - 1) % n
            } else {
                (i + 1) % n
            }
        };
        let set =
            |key: &str, value: &str| vec!["set".to_owned(), name.clone(), key.into(), value.into()];
        let args = match field {
            Done => return Flow::Close,
            Keyboard => return Flow::Keyboard,
            Cancel => {
                self.error = None;
                self.reset(shell);
                return Flow::Stay;
            }
            Details | Ground | Back => {
                self.details = match field {
                    Details => Some((Inner::Font, 0)),
                    Ground => Some((Inner::Ground, 0)),
                    _ => None,
                };
                self.reset(shell);
                return Flow::Stay;
            }
            Opacity | Cells | Blur => {
                let mut wanted = Context::opacity(shell);
                match field {
                    Cells => wanted.cells = !wanted.cells,
                    Blur => wanted.blur = !wanted.blur,
                    // Right is more, and it stops at either end.
                    _ => wanted = wanted.stepped(!reverse),
                }
                if wanted != Context::opacity(shell) {
                    shell.set_opacity(wanted);
                }
                self.reset(shell);
                return Flow::Stay;
            }
            ProfileOpacity => {
                // The window's own value stands beyond 100 %.
                let least = xiu_command::Opacity::LEAST;
                let at = |percent| xiu_command::Opacity {
                    percent,
                    ..xiu_command::Opacity::SOLID
                };
                let value = match p.opacity {
                    None if reverse => "100".into(),
                    None => return Flow::Stay,
                    Some(n) if reverse && n <= least => return Flow::Stay,
                    Some(n) if !reverse && n >= 100 => "-".into(),
                    Some(n) => at(n).stepped(!reverse).percent.to_string(),
                };
                set("opacity", &value)
            }
            Profile => {
                self.cycle_profile(shell, reverse);
                return Flow::Stay;
            }
            Layout => {
                let layouts = xiu_term::layout::Layout::ALL;
                let at = layouts
                    .iter()
                    .position(|&layout| layout == p.layout)
                    .unwrap();
                set("layout", layouts[next(at, layouts.len())].name())
            }
            Scheme => {
                let schemes: Vec<_> = PALETTES
                    .into_iter()
                    .chain(shell.schemes().iter().map(|(s, _)| s.as_str()))
                    .collect();
                let at = schemes
                    .iter()
                    .position(|&s| s == p.scheme)
                    .unwrap_or(schemes.len());
                let scheme = schemes
                    .get(next(at, schemes.len() + 1))
                    .copied()
                    .unwrap_or("-");
                set("scheme", scheme)
            }
            Tabs => {
                shell.choose_row_at(self.window.row_at.other());
                self.reset(shell);
                return Flow::Stay;
            }
            RightClick => {
                shell.choose_right_click(self.window.right_click.other());
                self.reset(shell);
                return Flow::Stay;
            }
            NewTabs => {
                shell.choose_new_tabs(self.window.new_tabs.other());
                self.reset(shell);
                return Flow::Stay;
            }
            Recent => {
                shell.keep_recents(!self.window.recent);
                self.reset(shell);
                return Flow::Stay;
            }
            AskQuit => {
                shell.choose_asks_to_quit(!self.window.asks_to_quit);
                self.reset(shell);
                return Flow::Stay;
            }
            Bell => set("bell", if p.bell { "off" } else { "on" }),
            Default => set("default", "on"),
            Offer(i) => {
                let Some(offer) = self.offers.as_ref().and_then(|o| o.get(usize::from(i))) else {
                    return Flow::Stay;
                };
                self.error = shell.choose_program(name, offer).err();
                if self.error.is_none() {
                    self.reset(shell);
                }
                return Flow::Stay;
            }
            Args => {
                let kept = match &self.edit {
                    Some((Url, edit)) => edit.text() == p.url,
                    Some((Program, edit)) => edit.text() == p.program,
                    _ => false,
                };
                if !kept {
                    self.error = Some("Save the change before editing arguments");
                    return Flow::Stay;
                }
                self.error = None;
                let value = if p.args.is_empty() {
                    String::new()
                } else {
                    p.args_text()
                };
                self.begin(Args, &value);
                return Flow::Stay;
            }
            Delete => {
                self.menu = panel(
                    vec![format!("Delete profile {name}?")],
                    vec![
                        row("profile.cancel", "Cancel", Cancel),
                        row("profile.confirm", "Delete profile", Confirm),
                    ],
                    0,
                );
                self.edit = Some((Delete, LineEditor::new()));
                self.opened += 1;
                return Flow::Stay;
            }
            Confirm => vec!["delete".into(), name.clone()],
            Append | Remove => {
                let Some((Startup, edit)) = &mut self.edit else {
                    return Flow::Stay;
                };
                let mut names: Vec<_> = edit.text().split(',').filter(|s| !s.is_empty()).collect();
                if field == Append {
                    if names.len() >= 64 {
                        self.error = Some("At most 64 startup tabs");
                        return Flow::Stay;
                    }
                    names.push(name);
                } else {
                    names.pop();
                }
                edit.set(&names.join(","));
                self.menu.focus = 0;
                self.error = None;
                return Flow::Stay;
            }
            Save => {
                let Some((key, edit)) = &self.edit else {
                    return Flow::Stay;
                };
                let value = edit.text();
                if *key == Sites {
                    self.error = shell.choose_sites(value).err();
                    if self.error.is_none() {
                        self.reset(shell);
                    }
                    return Flow::Stay;
                }
                let optional = if value.is_empty() { "-" } else { value };
                match key {
                    New => vec!["new".into(), value.into()],
                    Name => set("name", value),
                    Url => set("url", value),
                    Program => set("program", optional),
                    Args => set("args", optional),
                    Folder => set("folder", optional),
                    Font => set("font", optional),
                    Size => set("size", optional),
                    LineHeight => set("line-height", value),
                    LetterSpacing => set("letter-spacing", value),
                    Padding => set("padding", value),
                    Scrollback => set("scrollback", value),
                    Startup => set("startup", optional),
                    _ => return Flow::Stay,
                }
            }
            New | Name | Url | Program | Folder | Font | Size | LineHeight | LetterSpacing
            | Padding | Scrollback | Startup | Sites => {
                let value = match field {
                    Name => name.clone(),
                    Url => p.url.clone(),
                    Program => p.program.clone(),
                    Folder => p.folder.clone(),
                    Font => p.font.clone().unwrap_or_default(),
                    Size => p.size.map(|n| n.to_string()).unwrap_or_default(),
                    LineHeight => p.style.line_height.to_string(),
                    LetterSpacing => p.style.letter_spacing.to_string(),
                    Padding => p.style.padding.to_string(),
                    Scrollback => p.scrollback.to_string(),
                    Startup => self.snapshot.startup().join(","),
                    Sites => self.window.sites.as_deref().unwrap_or_default().join(", "),
                    _ => String::new(),
                };
                if field == Program {
                    shell.want_offers();
                    // Those of the last look stand until the next one is done.
                    self.offers = shell.offers().map(<[_]>::to_vec);
                }
                self.begin(field, &value);
                return Flow::Stay;
            }
        };
        match shell.profile_command(&args) {
            Ok(_) => {
                if matches!(self.edit, Some((New | Name, _))) {
                    self.selected.clone_from(args.last().unwrap());
                    self.focus = 0;
                }
                self.error = None;
            }
            Err(reason) => {
                self.error = Some(reason);
                if field == Save {
                    return Flow::Stay;
                }
            }
        }
        self.reset(shell);
        Flow::Stay
    }
}
