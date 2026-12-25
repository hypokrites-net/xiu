use super::*;
use crate::tab::tests::Harness;
use crate::window::tests::{stroke, ui};
use xiu_command::{Context, ProfileRequest};
use xiu_core::profile_store::MemoryFolder;
use xiu_core::profiles::Profile;
use xiu_pty::lifecycle::Kind;

type Ui = Xiu<()>;

/// As `xiu` does it from a program in a tab.
fn wire(x: &mut Ui, field: &str, value: &str) -> Result<String, &'static str> {
    let shell = x.shell.as_mut().unwrap();
    let answer = shell.profile(ProfileRequest::Set("default", field, value));
    x.sync_surfaces();
    answer
}

fn profile(x: &Ui) -> &Profile {
    x.shell.as_ref().unwrap().profiles().get("default").unwrap()
}

fn draw(x: &mut Ui, viewport: (u32, u32), now: u64) {
    if let Some(menu) = x.surfaces.widget() {
        let cell = xiu_core::grid::CellSize {
            width: 8,
            height: 16,
        };
        let layout = menu::layout(menu, viewport, cell, 1.0, menu::Anchor::Center, |_| 1);
        x.widget_pointer.presented(&x.surfaces, Some(layout));
    }
    x.program_shown(now);
}

/// The keys as they reach the question, and what each did there.
fn press(x: &mut Ui, keys: &[&str], now: u64) {
    for name in keys {
        let key = stroke(name, name);
        assert_eq!(x.route_stroke(&key, false, false), TabKey::Widget);
        let outcome = x
            .surfaces
            .widget_key(&key, now, x.widget_pointer.layout.as_ref());
        assert!(x.program_answer(now, outcome));
        x.sync_surfaces();
    }
}

const LARGE: (u32, u32) = (640, 480);

/// A window with a tab in front, its profiles kept in memory.
fn window() -> (Ui, MemoryFolder) {
    let mut x = ui(Harness::new(Kind::Linux).tab);
    let folder = MemoryFolder::default();
    x.profiles = ProfileStore::new(folder.clone());
    x.focused = true;
    (x, folder)
}

#[test]
fn a_program_of_a_tab_changes_what_starts_only_after_a_yes_to_the_whole_command() {
    let (mut x, folder) = window();
    assert!(
        wire(&mut x, "program", "zeta")
            .unwrap_err()
            .contains("asks first")
    );
    assert!(x.asks_program());
    let menu = x.surfaces.widget().unwrap().clone();
    assert!(menu.title_lines.contains(&"default: zeta".into()));
    assert_eq!(menu.items[menu.focus].action, menu::Action::Cancel);

    // Neither before it was drawn, nor for a second, nor while a part of it is out of sight.
    press(&mut x, &["ArrowUp", "Enter"], 10_000);
    assert!(x.asks_program());
    assert!(x.surfaces.message.as_ref().unwrap().contains("larger"));
    draw(&mut x, LARGE, 10_000);
    press(&mut x, &["Enter"], 10_999);
    assert!(x.asks_program());
    draw(&mut x, (100, 60), 11_000);
    press(&mut x, &["Enter"], 20_000);
    assert!(x.asks_program());
    assert!(profile(&x).program.is_empty());
    assert!(folder.file().is_none(), "nothing is kept");
    draw(&mut x, LARGE, 20_000);
    draw(&mut x, LARGE, 20_500);
    x.focused = false;
    let yes = MenuOutcome::Activate(menu::Action::AllowProgram);
    assert!(x.program_answer(21_000, yes));
    assert!(profile(&x).program.is_empty(), "the window is not in front");
    x.focused = true;
    press(&mut x, &["Enter"], 21_000);
    assert!(!x.asks_program());
    assert_eq!(profile(&x).program, "zeta");
    let kept = String::from_utf8(folder.file().unwrap()).unwrap();
    assert!(kept.contains("\tprogram=zeta\n"), "{kept}");
}

#[test]
fn the_first_enter_and_escape_say_no_and_then_it_is_quiet_for_a_minute() {
    for answer in ["Enter", " ", "Escape"] {
        let (mut x, folder) = window();
        wire(&mut x, "program", "zeta").unwrap_err();
        draw(&mut x, LARGE, 0);
        // Someone goes on typing in what was the tab a moment ago.
        press(&mut x, &["a", "l", "l", answer], 5_000);
        assert!(!x.asks_program(), "{answer:?}");
        assert!(profile(&x).program.is_empty());
        assert!(folder.file().is_none());
        x.pause_questions(64_999);
        assert!(
            wire(&mut x, "program", "zeta")
                .unwrap_err()
                .contains("minute")
        );
        assert!(!x.asks_program());
        x.pause_questions(65_000);
        wire(&mut x, "program", "zeta").unwrap_err();
        assert!(x.asks_program());
    }
}

#[test]
fn another_command_under_the_same_question_needs_its_own_second() {
    let (mut x, _) = window();
    wire(&mut x, "program", "zeta").unwrap_err();
    draw(&mut x, LARGE, 0);
    press(&mut x, &["ArrowUp"], 5_000);
    wire(&mut x, "args", "-c evil").unwrap_err();
    let menu = x.surfaces.widget().unwrap();
    assert!(menu.title_lines.contains(&"default: zeta -c evil".into()));
    assert_eq!(menu.items[menu.focus].action, menu::Action::Cancel);
    press(&mut x, &["ArrowUp", "Enter"], 5_000);
    draw(&mut x, LARGE, 5_000);
    press(&mut x, &["Enter"], 5_999);
    assert!(profile(&x).program.is_empty());
    // The folder of a profile without a program changes at once, and with it the question.
    let shell = x.shell.as_mut().unwrap();
    shell
        .profile(ProfileRequest::Set("default", "folder", "elsewhere"))
        .unwrap();
    press(&mut x, &["Enter"], 7_000);
    assert!(profile(&x).program.is_empty() && x.asks_program());
    let lines = &x.surfaces.widget().unwrap().title_lines;
    assert!(lines.contains(&"in elsewhere".into()));
    draw(&mut x, LARGE, 7_000);
    press(&mut x, &["ArrowUp", "Enter"], 8_000);
    assert_eq!(profile(&x).command().unwrap(), "zeta -c evil");
}

#[test]
fn it_waits_for_the_window_and_for_what_is_open_there() {
    let (mut x, _) = window();
    x.focused = false;
    wire(&mut x, "program", "zeta").unwrap_err();
    assert!(!x.asks_program());
    x.focused = true;
    x.surfaces.menu = Some(x.window_menu());
    x.sync_surfaces();
    assert!(!x.asks_program(), "the menu is open");
    x.surfaces.menu = None;
    x.keyboard.page.preferences();
    x.sync_surfaces();
    assert!(!x.asks_program(), "the settings are open");
    x.keyboard.dismiss();
    x.sync_surfaces();
    assert!(x.asks_program());
    // It came by itself: closing means the tab, not the window as for its menu.
    assert!(x.closes_tab());

    // Behind another program it stays, and is to be read for a second after that.
    draw(&mut x, LARGE, 0);
    x.focus_lost();
    x.sync_surfaces();
    assert!(x.asks_program());
    draw(&mut x, LARGE, 2_000);
    x.focus_gained(5_000.);
    x.sync_surfaces();
    assert!(x.asks_program());
    press(&mut x, &["ArrowUp", "Enter"], 5_000);
    assert!(profile(&x).program.is_empty());
    draw(&mut x, LARGE, 5_000);
    press(&mut x, &["Enter"], 5_999);
    assert!(profile(&x).program.is_empty());

    // A click beside it is no answer.
    assert!(x.program_answer(5_000, MenuOutcome::Back));
    assert!(x.asks_program());

    // By hand the same change is made meanwhile: there is nothing left to ask.
    let set = ["set", "default", "program", "zeta"].map(String::from);
    x.shell.as_mut().unwrap().profile_command(&set).unwrap();
    x.sync_surfaces();
    assert!(!x.asks_program() && !x.shell.as_ref().unwrap().asks());
    x.surfaces.menu = Some(x.window_menu());
    assert!(!x.closes_tab());
}

#[test]
fn output_of_a_tab_reaches_no_profile() {
    let h = Harness::new(Kind::Linux);
    let state = h.tab.state.clone();
    let mut x = ui(h.tab);
    x.focused = true;
    let before = x.shell.as_ref().unwrap().profiles().clone();
    let line = "xiu profile set default program evil";
    for text in [
        format!("\x1b]0;{line}\x07"),
        "\x1b]7;file:///evil\x07\x1b]9;9;evil\x07".to_owned(),
        "\x1b]52;c;ZXZpbA==\x07".to_owned(),
        "\x1b]1337;SetProfile=evil\x07\x1b]50;SetProfile=evil\x07".to_owned(),
        "\x1b]20463;xiu-profile;1;set;default;program;evil\x07".to_owned(),
        format!("\x1bP{line}\x1b\\\x1b_{line}\x1b\\\x1b^{line}\x1b\\{line}\r\n"),
    ] {
        state.with(|s| s.term.advance(text.as_bytes()));
        assert!(x.tab_wake(1).is_none());
        x.sync_surfaces();
        let shell = x.shell.as_mut().unwrap();
        assert_eq!(shell.profiles(), &before, "{text:?}");
        assert!(!shell.asks() && shell.take_tab().is_none());
    }
}

#[test]
fn a_change_outside_the_window_is_told() {
    let (mut x, folder) = window();
    let (mut other, _) = window();
    other.profiles = ProfileStore::new(folder.clone());
    let set = |x: &mut Ui, field: &str, value: &str| {
        let args = ["set", "default", field, value].map(String::from);
        x.shell.as_mut().unwrap().profile_command(&args).unwrap();
        x.sync_surfaces();
    };
    set(&mut x, "size", "20");
    set(&mut other, "program", "zeta");
    assert_eq!(other.surfaces.message, None, "its own");
    set(&mut x, "size", "21");
    assert_eq!(profile(&x).program, "zeta");
    assert!(x.surfaces.message.as_ref().unwrap().contains("See Root"));
    let shell = x.shell.as_ref().unwrap();
    let rows = x.keyboard.view(shell, 0).rows;
    let root: String = rows.into_iter().map(|r| r.text).collect();
    assert!(
        root.contains("Changed outside this window: default starts zeta"),
        "{root}"
    );
    x.surfaces.message = None;
    set(&mut x, "size", "22");
    assert_eq!(x.surfaces.message, None, "once");
}

#[test]
fn programs_are_looked_for_only_when_the_settings_show_them() {
    fn found() -> Vec<Offer> {
        vec![Offer {
            label: "zeta".into(),
            url: "shell://".into(),
            program: "/made/up/zeta".into(),
            args: Vec::new(),
        }]
    }
    fn never() -> Vec<Offer> {
        panic!("nobody asked")
    }
    let (mut x, _) = window();
    x.look_for_programs(never);
    x.keyboard.page.preferences();
    x.look_for_programs(never);
    assert!(x.programs.finder.is_none());
    let shell = x.shell.as_mut().unwrap();
    for name in ["ArrowDown", "ArrowDown", "ArrowDown", "Enter"] {
        x.keyboard.page.input(shell, &stroke(name, name), 0);
    }
    assert!(shell.offers().is_none());
    let until = Instant::now() + std::time::Duration::from_secs(20);
    while x.shell.as_ref().unwrap().offers().is_none() {
        assert!(Instant::now() < until);
        x.look_for_programs(found);
        std::thread::yield_now();
    }
    assert_eq!(x.shell.as_ref().unwrap().offers().unwrap(), found());
    assert!(x.programs.finder.is_none());
}
