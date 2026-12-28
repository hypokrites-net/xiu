use super::{Field::*, *};
use crate::menu::{MenuKey, activate, key};
use crate::shell::ShellInfo;
use xiu_term::layout::Layout as KeyLayout;

struct Screen {
    shell: Shell,
    prefs: Preferences,
}

impl Screen {
    fn new() -> Self {
        let mut shell = Shell::new(ShellInfo {
            version: "1".into(),
            renderer: "test".into(),
            account: "owner".into(),
            adapter: String::new(),
        });
        shell.set_schemes(&[("ball", ""), ("mystify", "")], Some("ball"));
        let prefs = Preferences::new(&shell);
        Self { shell, prefs }
    }

    fn press(&mut self, k: MenuKey) -> Flow {
        let action = key(&mut self.prefs.menu, k);
        self.prefs.answer(&mut self.shell, action, false)
    }

    fn choose(&mut self, field: Field, reverse: bool) {
        let menu = &mut self.prefs.menu;
        let at = menu
            .items
            .iter()
            .position(|row| row.action == Action::Preference(field))
            .unwrap();
        let outcome = activate(menu, at);
        assert_eq!(outcome, MenuOutcome::Activate(Action::Preference(field)));
        assert_eq!(
            self.prefs.answer(&mut self.shell, outcome, reverse),
            Flow::Stay
        );
    }

    fn enter(&mut self, field: Field, text: &str) {
        self.choose(field, false);
        self.prefs.editor().unwrap().take();
        self.prefs.insert(text);
        assert_eq!(self.press(MenuKey::Enter), Flow::Stay);
    }

    fn text(&mut self) -> &str {
        self.prefs.editor().unwrap().text()
    }
}

#[test]
fn a_setting_is_read_as_its_name_and_value_without_the_padding() {
    let mut ui = Screen::new();
    let check = |ui: &Screen, count: usize| {
        let settings = ui.prefs.menu.items.iter().filter(|r| r.name() != r.label);
        let mut n = 0;
        for row in settings {
            let value = row.spoken.value.as_deref().unwrap();
            assert!(row.label.starts_with(row.name()), "{}", row.label);
            assert!(row.label[16..].contains(value), "{}", row.label);
            n += 1;
        }
        assert_eq!(n, count);
    };
    check(&ui, 18);
    let rows = &ui.prefs.menu.items;
    assert_eq!(rows[5].spoken.value.as_deref(), Some("System"));
    assert_eq!(rows[9].spoken.checked, Some(true));
    let main = ui.prefs.stage();
    ui.choose(Details, false);
    check(&ui, 6);
    let details = ui.prefs.stage();
    assert_ne!(details, main);
    ui.press(MenuKey::Escape);
    assert_eq!(ui.prefs.stage(), main);
    // Each editor is another one, also for the same setting. The rows behind stay the same.
    let mut seen = vec![main, details];
    for field in [Name, Url, Name, Delete, Delete] {
        ui.choose(field, false);
        assert_eq!(ui.prefs.line().is_some(), field != Delete);
        assert!(!seen.contains(&ui.prefs.stage()));
        seen.push(ui.prefs.stage());
        ui.press(MenuKey::Escape);
        assert_eq!(ui.prefs.stage(), main);
    }
}

#[test]
fn keyboard_traverses_the_sections_and_escapes_one_level_at_a_time() {
    let mut ui = Screen::new();
    assert_eq!(ui.prefs.menu.title_lines[0], "Sessions & Preferences");
    assert_eq!(ui.prefs.menu.focus, 0);
    for field in [
        Details, Name, Url, Program, Folder, Layout, Scheme, Ground, Scrollback, Bell, Default,
        Startup, Tabs, RightClick, NewTabs, Recent, AskQuit, Keyboard, New, Delete, Done,
    ] {
        let menu = &ui.prefs.menu;
        assert_eq!(menu.items[menu.focus].action, Action::Preference(field));
        assert_eq!(ui.press(MenuKey::Tab), Flow::Stay);
    }
    assert_eq!(ui.prefs.menu.focus, 0);
    ui.press(MenuKey::Down);
    ui.press(MenuKey::Enter);
    assert_eq!(ui.text(), "default");
    ui.prefs.insert("-draft");
    assert_eq!(ui.press(MenuKey::Escape), Flow::Stay);
    assert!(ui.prefs.editor().is_none());
    assert_eq!(ui.prefs.menu.focus, 1);
    assert_eq!(ui.shell.take_profile_change(), None);
    ui.press(MenuKey::End);
    for _ in 0..3 {
        ui.press(MenuKey::BackTab);
    }
    assert_eq!(ui.press(MenuKey::Enter), Flow::Keyboard);
    ui.press(MenuKey::End);
    assert_eq!(ui.press(MenuKey::Enter), Flow::Close);
    assert_eq!(ui.press(MenuKey::Escape), Flow::Close);
}

#[test]
fn the_place_of_the_row_is_a_setting_of_the_window_and_follows_the_command() {
    let mut ui = Screen::new();
    let shown = |ui: &Screen| {
        let rows = &ui.prefs.menu.items;
        let row = rows.iter().find(|r| r.id == "window.tabs").unwrap();
        assert_eq!(row.name(), "Row of tabs");
        row.spoken.value.clone().unwrap()
    };
    assert_eq!(shown(&ui), "bottom");
    ui.choose(Tabs, false);
    assert_eq!(
        (shown(&ui).as_str(), ui.shell.row_at()),
        ("top", RowAt::Top)
    );
    assert_eq!(ui.shell.take_row_at_change(), Some(RowAt::Top));
    let focus = |ui: &Screen| ui.prefs.menu.items[ui.prefs.menu.focus].id;
    assert_eq!(focus(&ui), "window.tabs");
    ui.choose(Tabs, true);
    assert_eq!(shown(&ui), "bottom");
    assert_eq!(ui.shell.take_profile_change(), None);
    // The command changes it while the panel is open: the keys stay where they are.
    ui.press(MenuKey::Up);
    ui.shell.choose_row_at(RowAt::Top);
    assert!(!ui.prefs.refresh(&ui.shell));
    assert_eq!(
        (shown(&ui).as_str(), focus(&ui)),
        ("top", "profile.startup")
    );
    // Nothing that is being typed is lost for it.
    ui.choose(Folder, false);
    ui.prefs.insert("draft");
    ui.shell.choose_row_at(RowAt::Bottom);
    ui.prefs.refresh(&ui.shell);
    assert_eq!(ui.text(), "draft");
    ui.press(MenuKey::Escape);
    assert_eq!(shown(&ui), "bottom");
}

#[test]
fn profile_fields_and_choice_cycles_change_only_the_selected_profile() {
    let mut ui = Screen::new();
    ui.enter(New, "dev");
    ui.enter(Name, "work");
    ui.enter(Url, "https://example.org/");
    ui.enter(Folder, "a  folder");
    ui.enter(Scrollback, "36");
    ui.choose(Layout, true);
    ui.choose(Scheme, true);
    ui.choose(Bell, false);
    ui.choose(Default, false);
    let profiles = ui.shell.profiles();
    assert_eq!(profiles.all().len(), 2);
    assert!(profiles.get("dev").is_none());
    assert_eq!(profiles.default_name(), "work");
    assert_eq!(
        profiles.get("default").unwrap(),
        &crate::profiles::Profile::default()
    );
    let p = profiles.get("work").unwrap();
    assert_eq!(p.url, "https://example.org/");
    assert_eq!(p.folder, "a  folder");
    assert_eq!(p.scrollback, 36);
    assert_eq!(p.layout, KeyLayout::Colemak);
    assert_eq!(p.scheme, "mystify");
    assert!(!p.bell);
    assert_eq!(ui.shell.scheme(), Some("ball"));
    assert_eq!(ui.shell.take_tab(), None);
    ui.prefs = Preferences::new(&ui.shell);
    ui.choose(Details, false);
    ui.choose(Profile, true);
    assert!(ui.prefs.menu.items[0].label.contains("default"));
    ui.choose(Profile, false);
    assert!(ui.prefs.menu.items[0].label.contains("work"));
    ui.choose(Back, false);
    ui.choose(Layout, false);
    ui.choose(Scheme, false);
    ui.enter(Folder, "");
    let p = ui.shell.profiles().get("work").unwrap();
    assert_eq!(p.layout, KeyLayout::System);
    assert!(p.scheme.is_empty() && p.folder.is_empty());
}

#[test]
fn profile_details_edit_only_the_chosen_fonts_and_return_to_the_picker() {
    let mut ui = Screen::new();
    ui.enter(New, "work");
    ui.press(MenuKey::Enter);
    assert_eq!(ui.prefs.menu.title_lines[0], "Font & size");
    for (field, value, label) in [
        (Font, "Test Mono", "Test Mono"),
        (Size, "28", "28 px"),
        (LineHeight, "1.4", "140%"),
        (LetterSpacing, "4", "4 px"),
        (Padding, "10", "10 px"),
    ] {
        ui.enter(field, value);
        let menu = &ui.prefs.menu;
        let row = &menu.items[menu.focus];
        assert_eq!(row.action, Action::Preference(field));
        assert!(row.label.ends_with(label), "{}", row.label);
        ui.press(MenuKey::Enter);
        assert_eq!(ui.text(), if field == LineHeight { "140" } else { value });
        ui.press(MenuKey::Escape);
    }
    let saved = ui.shell.take_profile_change().unwrap();
    assert_eq!(
        saved.get("default").unwrap(),
        &crate::profiles::Profile::default()
    );
    let p = saved.get("work").unwrap();
    assert_eq!(p.font.as_deref(), Some("Test Mono"));
    assert_eq!(p.size, Some(28));
    assert_eq!(p.style.line_height, 140);
    assert_eq!(p.style.letter_spacing, 4);
    assert_eq!(p.style.padding, 10);
    assert_eq!(ui.shell.take_tab(), None);
    ui.enter(Font, "");
    ui.enter(Size, "");
    let p = ui.shell.profiles().get("work").unwrap();
    assert_eq!((&p.font, p.size), (&None, None));
    assert_eq!(ui.press(MenuKey::Escape), Flow::Stay);
    assert_eq!(ui.prefs.menu.title_lines[0], "Sessions & Preferences");
    assert_eq!(ui.prefs.menu.focus, 0);
    assert_eq!(ui.press(MenuKey::Escape), Flow::Close);
}

#[test]
fn the_see_through_panel_changes_the_window_and_one_profile_and_says_why_not() {
    let mut ui = Screen::new();
    let value = |ui: &Screen, field| {
        let mut rows = ui.prefs.menu.items.iter();
        let row = rows
            .find(|row| row.action == Action::Preference(field))
            .unwrap();
        row.spoken.value.clone().unwrap()
    };
    assert_eq!(value(&ui, Ground), "100 % (solid)");
    let main = ui.prefs.stage();
    ui.choose(Ground, false);
    assert_ne!(ui.prefs.stage(), main);
    assert_eq!(ui.shell.take_opacity_change(), None);
    // Left is less, Right is more, and it stops at both ends, by the arrows and by Enter
    let arrows = |ui: &Screen, row: usize| {
        let arrows = ui.prefs.menu.items[row].arrows.as_ref().unwrap();
        assert!(arrows.ordered);
        (arrows.less, arrows.more)
    };
    assert_eq!(arrows(&ui, 0), (true, false));
    assert_eq!(ui.press(MenuKey::Enter), Flow::Stay);
    assert!(ui.prefs.step(&mut ui.shell, 0, true));
    assert_eq!(value(&ui, Opacity), "100 % (solid)");
    assert_eq!(ui.shell.take_opacity_change(), None, "nothing to keep");
    for _ in 0..20 {
        assert!(ui.prefs.step(&mut ui.shell, 0, false));
    }
    assert_eq!(value(&ui, Opacity), "30 %");
    assert_eq!(arrows(&ui, 0), (false, true));
    ui.choose(Opacity, true);
    assert_eq!(value(&ui, Opacity), "30 %");
    for _ in 0..13 {
        ui.choose(Opacity, false);
        assert!(arrows(&ui, 0).0);
    }
    assert_eq!(value(&ui, Opacity), "95 %");
    assert_eq!(arrows(&ui, 0), (true, true));
    ui.choose(Cells, false);
    ui.choose(Blur, false);
    assert_eq!(
        ui.shell.take_opacity_change().as_deref(),
        Some("95 cells blur")
    );
    // the profile follows the window until it has a value of its own: that stands beyond 100 %
    assert_eq!(value(&ui, ProfileOpacity), "Window");
    assert_eq!(arrows(&ui, 1), (true, false));
    for (reverse, expected, kept) in [
        (false, "Window", None),
        (true, "100 % (solid)", Some(100)),
        (true, "95 %", Some(95)),
        (false, "100 % (solid)", Some(100)),
        (false, "Window", None),
        (false, "Window", None),
    ] {
        ui.choose(ProfileOpacity, reverse);
        assert_eq!(value(&ui, ProfileOpacity), expected);
        assert_eq!(ui.shell.profiles().get("default").unwrap().opacity, kept);
    }
    for _ in 0..20 {
        ui.choose(ProfileOpacity, true);
    }
    assert_eq!(value(&ui, ProfileOpacity), "30 %");
    assert_eq!(arrows(&ui, 1), (false, true));
    for _ in 0..15 {
        ui.choose(ProfileOpacity, false);
    }
    assert_eq!(value(&ui, ProfileOpacity), "Window");
    // what the system does not do is said, and follows it while the panel is open
    assert!(ui.prefs.menu.title_lines[1].contains("Left and Right"));
    ui.shell
        .set_opacity_limits(Some("no compositor runs"), Some("not here"));
    assert!(!ui.prefs.refresh(&ui.shell));
    assert_eq!(
        ui.prefs.menu.title_lines[1],
        "The window stays solid: no compositor runs"
    );
    assert_eq!(value(&ui, Blur), "On   ·   not here");
    ui.press(MenuKey::Escape);
    assert_eq!(ui.prefs.stage(), main);
    assert_eq!(value(&ui, Ground), "95 %");
    // what the command asks to know whether a reason is due
    for (value, asked) in [("100", false), ("60", true), ("-", false)] {
        let args = ["set", "default", "opacity", value].map(String::from);
        ui.shell.profile_command(&args).unwrap();
        assert_eq!(ui.shell.see_through_profile(), asked, "{value}");
    }
}

const VIEWPORTS: [(u32, u32); 4] = [(1200, 800), (900, 300), (420, 200), (200, 120)];

fn drawn(ui: &Screen, viewport: (u32, u32)) -> crate::menu::Layout {
    let cell = crate::grid::CellSize {
        width: 10,
        height: 20,
    };
    let anchor = crate::menu::Anchor::Center;
    crate::menu::layout(&ui.prefs.menu, viewport, cell, 1., anchor, |_| 1)
}

#[test]
fn a_value_that_changes_moves_neither_the_panel_nor_what_is_under_the_mouse() {
    let mut ui = Screen::new();
    ui.enter(New, "a-profile-with-a-rather-long-name");
    ui.enter(Url, "ssh://somebody@a-computer-with-a-long-name.example");
    for limits in [(None, None), (Some("no compositor runs"), Some("not here"))] {
        ui.shell.set_opacity_limits(limits.0, limits.1);
        for panel in [Done, Details, Ground] {
            ui.prefs = Preferences::new(&ui.shell);
            if panel != Done {
                ui.choose(panel, false);
            }
            for viewport in VIEWPORTS {
                for row in 0..ui.prefs.menu.items.len() {
                    if ui.prefs.menu.items[row].arrows.is_none() {
                        continue;
                    }
                    ui.prefs.menu.top = None;
                    ui.prefs.menu.focus = row.saturating_sub(1);
                    let shown = drawn(&ui, viewport);
                    if shown.row(row).is_none() {
                        continue;
                    }
                    let mut values = std::collections::BTreeSet::new();
                    // As a click does it: the rows stay from the first that is shown.
                    ui.prefs.menu.top = Some(shown.first_item);
                    for click in 0..40 {
                        assert!(ui.prefs.step(&mut ui.shell, row, click >= 20));
                        values.insert(ui.prefs.menu.items[row].spoken.value.clone());
                        let now = drawn(&ui, viewport);
                        assert_eq!(now.panel, shown.panel);
                        assert_eq!(now.rows, shown.rows);
                        assert_eq!(now.first_item, shown.first_item);
                        let places = |l: &crate::menu::Layout| {
                            l.arrows(row).unwrap().map(|a| (a.glyph, a.target))
                        };
                        assert_eq!(places(&now), places(&shown));
                    }
                    assert!(values.len() > 1);
                }
            }
        }
    }
}

#[test]
fn the_arrows_have_room_for_a_finger_and_stay_where_the_window_is_narrow() {
    let mut ui = Screen::new();
    ui.enter(New, "w");
    ui.choose(Ground, false);
    for panel in [Ground, Done] {
        if panel == Done {
            ui.press(MenuKey::Escape);
        }
        for viewport in VIEWPORTS {
            for row in 0..ui.prefs.menu.items.len() {
                ui.prefs.menu.focus = row;
                let g = drawn(&ui, viewport);
                let arrows = ui.prefs.menu.items[row].arrows.clone();
                assert_eq!(g.arrows(row).is_some(), arrows.is_some());
                let (Some(arrows), Some([less, more])) = (arrows, g.arrows(row)) else {
                    continue;
                };
                let line = &g.row_text[row - g.first_item][0];
                let text = |a: &crate::menu::Arrow| {
                    let column = (a.glyph.x - g.focus.x - 10) / 10;
                    line.chars().nth(column as usize).unwrap_or(' ')
                };
                assert_eq!(text(less), if arrows.less { '‹' } else { ' ' });
                assert_eq!(text(more), if arrows.more { '›' } else { ' ' });
                assert_eq!((less.on, more.on), (arrows.less, arrows.more));
                assert!(line.chars().count() * 10 <= g.panel.width as usize - 20);
                for (arrow, is_more) in [(less, false), (more, true)] {
                    let (glyph, target) = (arrow.glyph, arrow.target);
                    assert!(target.width >= 24 && target.height >= 24, "{target:?}");
                    let at = |x| (f64::from(x), f64::from(target.y));
                    for x in [glyph.x, glyph.x + 9, target.x, target.x + target.width - 1] {
                        assert_eq!(g.arrow(row, at(x)), Some(is_more), "{x} {target:?}");
                    }
                    assert!(target.x >= g.panel.x);
                    assert!(target.x + target.width <= g.panel.x + g.panel.width);
                }
                assert!(less.target.x + less.target.width <= more.target.x);
            }
        }
    }
}

#[test]
fn lists_without_an_order_go_round_and_the_right_click_is_a_setting_of_the_window() {
    let mut ui = Screen::new();
    let value = |ui: &Screen, id: &str| {
        let row = ui.prefs.menu.items.iter().find(|r| r.id == id).unwrap();
        (
            row.spoken.value.clone().unwrap(),
            row.arrows.clone().unwrap(),
        )
    };
    // One profile alone: its arrows lead nowhere.
    let (_, arrows) = value(&ui, "profile.pick");
    assert!(!arrows.less && !arrows.more);
    ui.enter(New, "work");
    for id in ["profile.pick", "profile.layout", "profile.scheme"] {
        let row = ui.prefs.menu.items.iter().position(|r| r.id == id).unwrap();
        let start = value(&ui, id).0;
        for more in [true, false] {
            let mut steps = 0;
            loop {
                let (_, arrows) = value(&ui, id);
                assert!(arrows.less && arrows.more && !arrows.ordered);
                ui.prefs.step(&mut ui.shell, row, more);
                steps += 1;
                if value(&ui, id).0 == start {
                    break;
                }
            }
            assert!(steps > 1, "{id}");
        }
    }
    use crate::controls::RightClick as To;
    assert_eq!(value(&ui, "window.right-click").0, "Menu");
    ui.choose(RightClick, false);
    assert_eq!(value(&ui, "window.right-click").0, "To the program");
    assert_eq!(ui.shell.take_right_click_change(), Some(To::Program));
    ui.shell.choose_right_click(To::Menu);
    ui.prefs.refresh(&ui.shell);
    assert_eq!(value(&ui, "window.right-click").0, "Menu");
    use crate::controls::NewTabs as Opens;
    assert_eq!(value(&ui, "window.new-tabs").0, "Session options");
    ui.choose(NewTabs, false);
    assert_eq!(value(&ui, "window.new-tabs").0, "Default profile");
    assert_eq!(ui.shell.take_new_tabs_change(), Some(Opens::Default));
    let kept = |ui: &Screen| {
        let mut rows = ui.prefs.menu.items.iter();
        let row = rows.find(|r| r.id == "window.recent").unwrap();
        row.spoken.value.clone().unwrap()
    };
    assert_eq!(kept(&ui), "Kept");
    ui.choose(Recent, false);
    assert_eq!(kept(&ui), "Not kept");
    assert_eq!(ui.shell.take_recents_change().as_deref(), Some("off"));
    // A row without arrows has no steps.
    assert!(!ui.prefs.step(&mut ui.shell, 1, true));
}

/// Closing the window asks nothing until somebody wants it, and the row says in words what it is about.
#[test]
fn asking_before_quitting_is_off_until_a_person_switches_it_on() {
    let mut ui = Screen::new();
    let shown = |ui: &Screen| {
        let mut rows = ui.prefs.menu.items.iter();
        let row = rows.find(|r| r.id == "window.ask-quit").unwrap();
        (row.label.clone(), row.spoken.checked)
    };
    let row = |value: &str| format!("Ask before quitting while programs run   {value}");
    assert!(!ui.shell.asks_to_quit());
    assert_eq!(shown(&ui), (row("Off"), Some(false)));
    for on in [true, false] {
        ui.choose(AskQuit, false);
        assert_eq!(shown(&ui).1, Some(on));
        assert_eq!(ui.shell.take_asks_to_quit_change(), Some(on));
        assert_eq!(ui.shell.take_asks_to_quit_change(), None, "kept once");
    }
    ui.shell.set_asks_to_quit(true);
    assert_eq!(ui.shell.take_asks_to_quit_change(), None);
    ui.prefs.refresh(&ui.shell);
    assert_eq!(shown(&ui), (row("On"), Some(true)));
}

/// The person alone says which sites Xiu fetches: hosts are added and removed here, and a wrong one changes nothing.
#[test]
fn the_sites_that_xiu_shows_are_added_and_removed_as_a_list() {
    let mut ui = Screen::new();
    let none = |ui: &Screen| ui.prefs.menu.items.iter().all(|r| r.id != "window.sites");
    assert!(none(&ui), "a Xiu without pages has no such setting");
    ui.shell.restore_sites(Some("demo.example.org"));
    ui.prefs.refresh(&ui.shell);
    let shown = |ui: &Screen| {
        let mut rows = ui.prefs.menu.items.iter();
        let row = rows.find(|r| r.id == "window.sites").unwrap();
        row.spoken.value.clone().unwrap()
    };
    assert_eq!(shown(&ui), "demo.example.org");
    ui.choose(Sites, false);
    assert_eq!(ui.text(), "demo.example.org");
    ui.prefs.insert(", https://a.test/x");
    ui.press(MenuKey::Enter);
    assert_eq!(shown(&ui), "demo.example.org and 1 more");
    let kept = ui.shell.take_sites_change();
    assert_eq!(kept.as_deref(), Some("demo.example.org a.test"));
    ui.enter(Sites, "http://b.test");
    assert_eq!(ui.text(), "http://b.test", "the draft stays");
    ui.prefs.show_edit(68);
    assert!(ui.prefs.menu.title_lines[1].contains("hosts such as"));
    ui.press(MenuKey::Escape);
    assert_eq!(ui.shell.take_sites_change(), None);
    ui.enter(Sites, "");
    assert_eq!(shown(&ui), "None");
    assert_eq!(ui.shell.take_sites_change().as_deref(), Some("-"));
    assert_eq!(ui.shell.take_profile_change(), None);
}

#[test]
fn details_keep_invalid_drafts_and_discard_edits_on_external_changes() {
    let mut ui = Screen::new();
    ui.choose(Details, false);
    for (field, value) in [
        (Font, r"..\font.ttf"),
        (Size, "65"),
        (LineHeight, "2.01"),
        (LetterSpacing, "-1"),
        (Padding, "65"),
    ] {
        ui.enter(field, value);
        ui.prefs.show_edit(64);
        assert_eq!(ui.text(), value);
        assert!(!ui.prefs.menu.title_lines[1].is_empty());
        ui.press(MenuKey::Escape);
        assert!(ui.shell.take_profile_change().is_none());
    }
    ui.choose(Font, false);
    ui.prefs.insert("Draft");
    ui.shell
        .profile_command(&["set", "default", "font", "Other"].map(String::from))
        .unwrap();
    ui.press(MenuKey::Enter);
    assert!(!ui.prefs.editing());
    assert_eq!(ui.prefs.menu.title_lines[0], "Sessions & Preferences");
    assert!(ui.prefs.menu.title_lines[1].contains("changed"));
    assert_eq!(
        ui.shell.profiles().get("default").unwrap().font.as_deref(),
        Some("Other")
    );
}

#[test]
fn arguments_under_session_url_preserve_unsaved_edits_and_share_command_validation() {
    let mut ui = Screen::new();
    ui.choose(Url, false);
    ui.prefs.insert("draft");
    ui.choose(Args, false);
    assert_eq!(ui.text(), "shell://draft");
    ui.prefs.show_edit(48);
    assert!(ui.prefs.menu.title_lines[1].contains("Save"));
    ui.press(MenuKey::Escape);
    ui.choose(Url, false);
    ui.enter(Args, "-NoLogo -NoProfile");
    assert_eq!(
        ui.shell.profiles().get("default").unwrap().args,
        ["-NoLogo", "-NoProfile"]
    );
    ui.choose(Url, false);
    ui.choose(Args, false);
    assert_eq!(ui.text(), "-NoLogo -NoProfile");
    ui.prefs.insert(" -Command");
    ui.press(MenuKey::Enter);
    assert!(ui.text().ends_with("-Command"));
    assert_eq!(ui.shell.profiles().get("default").unwrap().args.len(), 2);
    ui.prefs.editor().unwrap().take();
    ui.press(MenuKey::Enter);
    assert_eq!(ui.shell.profiles(), &Profiles::default());
}

fn offer(label: &str, url: &str, program: &str, args: &[&str]) -> crate::profiles::Offer {
    crate::profiles::Offer {
        label: label.into(),
        url: url.into(),
        program: program.into(),
        args: args.iter().map(|a| (*a).to_owned()).collect(),
    }
}

#[test]
fn a_program_is_chosen_from_what_was_found_or_typed() {
    let mut ui = Screen::new();
    let shown = |ui: &Screen| {
        let p = Preferences::new(&ui.shell);
        p.menu.items[3].spoken.value.clone().unwrap()
    };
    assert_eq!(shown(&ui), "Standard shell");
    assert!(
        !ui.shell.take_offers_wanted(),
        "nobody looks before it is shown"
    );
    ui.choose(Program, false);
    assert!(ui.shell.take_offers_wanted());
    assert!(!ui.shell.take_offers_wanted());
    let wait = &ui.prefs.menu.items[1];
    assert!(wait.label.contains("Looking") && wait.enabled.is_err());

    // What was typed meanwhile stays when they come.
    ui.prefs.insert("py");
    ui.shell.set_offers(vec![
        offer("Standard shell", "shell://", "", &[]),
        offer("WSL Ubuntu", "wsl://", "", &["-d", "Ubuntu"]),
        offer("Git Bash", "shell://", "bash", &["--login", "-i"]),
    ]);
    assert!(!ui.prefs.refresh(&ui.shell));
    assert_eq!(ui.text(), "py");
    let labels: Vec<_> = ui
        .prefs
        .menu
        .items
        .iter()
        .map(|i| i.label.as_str())
        .collect();
    assert_eq!(
        labels[1..],
        [
            "Standard shell   ·   now",
            "WSL Ubuntu",
            "Git Bash",
            "Edit arguments…",
            "Save",
            "Cancel"
        ]
    );
    ui.choose(Offer(2), false);
    assert!(ui.prefs.editor().is_none());
    assert_eq!(shown(&ui), "bash --login -i");
    ui.choose(Program, false);
    ui.choose(Offer(1), false);
    let p = ui.shell.profiles().get("default").unwrap();
    assert_eq!(
        (p.url.as_str(), p.command(), p.args.len()),
        ("wsl://", None, 2)
    );
    assert_eq!(shown(&ui), "By the session URL");
    // A program needs shell://, which only an offer sets with it.
    ui.enter(Program, "zeta");
    ui.prefs.show_edit(68);
    assert!(ui.prefs.menu.title_lines[1].contains("shell://"));
    ui.press(MenuKey::Escape);
    ui.choose(Program, false);
    ui.choose(Offer(0), false);
    ui.enter(Program, "zeta");
    ui.choose(Program, false);
    assert_eq!(ui.text(), "zeta");
    ui.prefs.insert("x");
    ui.choose(Args, false);
    assert_eq!(ui.text(), "zetax", "save it first");
    ui.press(MenuKey::Escape);
    ui.choose(Program, false);
    ui.enter(Args, "\"a b\" c");
    assert_eq!(shown(&ui), "zeta \"a b\" c");
    ui.enter(Program, "");
    assert_eq!(ui.shell.profiles(), &Profiles::default());
    assert!(ui.shell.asked_starts().is_empty(), "all by hand");
}

#[test]
fn more_programs_than_rows_leave_the_rest_to_typing() {
    let mut ui = Screen::new();
    let many = (0..40).map(|i| offer(&format!("p{i}"), "shell://", &format!("p{i}"), &[]));
    ui.shell.set_offers(many.collect());
    ui.choose(Program, false);
    let ids: Vec<_> = ui.prefs.menu.items.iter().map(|i| i.id).collect();
    assert_eq!(ids.len(), 24 + 4);
    assert!(ids.iter().enumerate().all(|(i, id)| !ids[..i].contains(id)));
    ui.choose(Offer(23), false);
    let p = ui.shell.profiles().get("default").unwrap();
    assert_eq!(p.command().unwrap(), "p23");
}

#[test]
fn startup_edits_keep_repetitions_and_commit_only_on_save() {
    let mut ui = Screen::new();
    ui.enter(New, "work");
    ui.choose(Startup, false);
    ui.choose(Remove, false);
    assert_eq!(ui.text(), "");
    ui.prefs.insert("work,default");
    ui.choose(Append, false);
    ui.choose(Append, false);
    assert_eq!(ui.text(), "work,default,work,work");
    ui.choose(Remove, false);
    assert_eq!(ui.text(), "work,default,work");
    assert!(ui.shell.profiles().startup().is_empty());
    assert_eq!(ui.prefs.menu.focus, 0);
    ui.press(MenuKey::Enter);
    assert_eq!(ui.shell.profiles().startup(), ["work", "default", "work"]);
    ui.choose(Startup, false);
    assert_eq!(ui.text(), "work,default,work");
    ui.choose(Remove, false);
    ui.choose(Cancel, false);
    assert_eq!(ui.shell.profiles().startup(), ["work", "default", "work"]);
    ui.enter(Startup, "");
    assert!(ui.shell.profiles().startup().is_empty());
    ui.choose(Startup, false);
    let full = ["work"; 64].join(",");
    ui.prefs.insert(&full);
    ui.choose(Append, false);
    ui.prefs.show_edit(40);
    assert!(ui.prefs.menu.title_lines[1].contains("64"));
    assert_eq!(ui.text(), full);
    ui.press(MenuKey::Home);
    ui.press(MenuKey::Enter);
    assert_eq!(ui.shell.profiles().startup().len(), 64);
}

#[test]
fn a_refused_url_and_invalid_fields_retain_the_draft_without_a_partial_write() {
    let mut ui = Screen::new();
    for (field, value) in [
        (Url, "shell://host"),
        (New, "bad,name"),
        (Name, "a b"),
        (Scrollback, "10001"),
        (Startup, "missing"),
    ] {
        ui.enter(field, value);
        ui.prefs.show_edit(48);
        assert_eq!(ui.text(), value);
        let notice = &ui.prefs.menu.title_lines[1];
        assert!(!notice.is_empty());
        if field == Url {
            assert_eq!(notice, "Session URL refused");
        }
        assert_eq!(ui.shell.profiles(), &Profiles::default());
        assert_eq!(ui.shell.take_profile_change(), None);
        assert_eq!(ui.press(MenuKey::Escape), Flow::Stay);
    }
    ui.enter(Scrollback, "invalid");
    ui.prefs.editor().unwrap().take();
    ui.prefs.insert("0");
    ui.press(MenuKey::Enter);
    assert_eq!(ui.shell.profiles().get("default").unwrap().scrollback, 0);
}

#[test]
fn delete_starts_on_cancel_and_only_confirms_an_unreferenced_profile() {
    let mut ui = Screen::new();
    ui.enter(New, "work");
    ui.choose(Delete, false);
    assert!(ui.prefs.editor().is_none());
    ui.press(MenuKey::Enter);
    assert!(ui.shell.profiles().get("work").is_some());
    ui.choose(Delete, false);
    ui.press(MenuKey::Escape);
    // A delayed release after cancelling cannot confirm an invisible button.
    let stale = MenuOutcome::Activate(Action::Preference(Confirm));
    assert_eq!(ui.prefs.answer(&mut ui.shell, stale, false), Flow::Stay);
    assert!(ui.shell.profiles().get("work").is_some());
    ui.choose(Delete, false);
    ui.choose(Confirm, false);
    assert!(ui.shell.profiles().get("work").is_none());
    assert!(ui.prefs.menu.items[0].label.contains("default"));
    ui.choose(Delete, false);
    ui.choose(Confirm, false);
    assert_eq!(ui.shell.profiles(), &Profiles::default());
    assert!(ui.prefs.menu.title_lines[1].contains("default"));
}

#[test]
fn commands_and_reads_invalidate_pending_edits_and_confirmations() {
    let mut ui = Screen::new();
    ui.enter(New, "work");
    ui.choose(Delete, false);
    ui.press(MenuKey::End);
    ui.shell
        .profile_command(&["set", "work", "bell", "off"].map(String::from))
        .unwrap();
    assert_eq!(ui.press(MenuKey::Enter), Flow::Stay);
    assert!(!ui.shell.profiles().get("work").unwrap().bell);
    assert!(ui.prefs.menu.title_lines[1].contains("changed"));
    ui.choose(Folder, false);
    ui.prefs.insert("old");
    ui.shell.restore_profiles(Profiles::default());
    ui.press(MenuKey::Enter);
    assert!(ui.prefs.editor().is_none());
    assert!(ui.prefs.menu.items[0].label.contains("default"));
    assert_eq!(ui.shell.profiles(), &Profiles::default());
    assert_eq!(ui.shell.take_profile_change(), None);
    assert!(!ui.prefs.refresh(&ui.shell));
}

#[test]
fn editor_keeps_a_grapheme_boundary_at_the_caret_and_rejects_whole_bad_inserts() {
    let mut ui = Screen::new();
    ui.choose(Folder, false);
    let text = format!("{}修e\u{301}x", "a".repeat(100));
    ui.prefs.insert(&text);
    ui.prefs.show_preedit(4, "仮");
    assert!(ui.prefs.menu.items[0].label.ends_with("x仮|"));
    assert_eq!(ui.text(), text);
    ui.prefs.editor().unwrap().left();
    ui.prefs.show_edit(4);
    assert!(ui.prefs.menu.items[0].label.starts_with("修e\u{301}|"));
    ui.prefs.show_edit(0);
    assert!(ui.prefs.menu.items[0].label.starts_with('|'));
    for input in ["a\nprofile delete default", "b\0c", &"修".repeat(5500)] {
        ui.prefs.insert(input);
        ui.prefs.show_edit(40);
        assert_eq!(ui.text(), text);
        assert!(ui.prefs.menu.title_lines[1].contains("limit"));
    }
    ui.prefs.insert("b");
    ui.prefs.show_edit(80);
    let (left, right) = ui.prefs.menu.items[0].label.split_once('|').unwrap();
    assert!(str_width(left) < 68);
    assert!(left.ends_with("修e\u{301}b"));
    assert!(right.starts_with('x'));
}
