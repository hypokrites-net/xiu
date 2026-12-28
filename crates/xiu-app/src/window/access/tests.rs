//! The whole window as a reader gets it, without a window: frames are laid out by the functions
//! that lay out the drawn ones, and keys take the route of `Xiu::key`.
use super::super::tests::{empty_ui, recv, stroke, ui};
use super::super::*;
use super::act::Step;
use super::build::Frame;
use super::tree::{Action, Change, Id, Node, Role, Tree};
use super::{Key, Link, Refused};
use crate::tab::access::{Event, MAX_EVENTS};
use crate::tab::scroll::Motion;
use crate::tab::tests::Harness;
use xiu_core::controls::{Action as Action_, RowAt};
use xiu_core::grid::{CellSize, Margins, grid_size, margins};
use xiu_core::menu::Reserved;
use xiu_core::scene::{Camera, Grid, Pose};
use xiu_core::shell::Key as EditorKey;
use xiu_pty::lifecycle::Kind;
use xiu_render::{TabBars, TabHits, menu_layout};
use xiu_term::layout::Layout as KeyLayout;

pub(super) const NONE: ModifiersState = ModifiersState::empty();
const CTRL: ModifiersState = ModifiersState::CONTROL;
pub(super) const BOTH: ModifiersState = CTRL.union(ModifiersState::SHIFT);

pub(super) type Ui = Xiu<()>;
#[cfg(feature = "page")]
#[path = "keys_tests.rs"]
mod keys_tests;
#[path = "range_tests.rs"]
pub(super) mod range_tests;

/// What `Xiu::draw` does around the renderer, for a frame that is presented. Returns its grid.
pub(super) fn show_at(x: &mut Ui, scale: f64) -> Option<(Camera, Grid)> {
    let px = |n: f64| (n * scale) as u32;
    let size = (px(640.), px(320.));
    let cell = CellSize {
        width: px(8.),
        height: px(16.),
    };
    let edge = margins(scale);
    let title = edge.top.max(cell.height);
    let at = x.shell.as_ref().unwrap().row_at();
    let edge = match at {
        RowAt::Bottom => Margins {
            top: title,
            bottom: edge.bottom.max(cell.height),
            ..edge
        },
        RowAt::Top => Margins {
            top: title + cell.height,
            ..edge
        },
    };
    let (cols, rows) = grid_size(size, cell, edge);
    let _ = x.pointer.set_scale(scale);
    let _ = x.pointer.set_size(size);
    x.shell.as_mut().unwrap().resize(cols, rows);
    x.resize_tab(Some(Size::cells(cols as u16, rows as u16).into()));
    x.follow_overlay();
    let (shown, page) = (x.shown(), x.keyboard.page.active());
    let frame = x.surfaces.frame(
        shown && !page,
        x.focused,
        0,
        &mut (),
        |_, term, look, extras| PresentedTab::new(look.identity, term, extras),
        |_, tab, _| tab,
    );
    let tab = match &frame {
        FrameInput::Tab(tab) => Some(*tab),
        _ => None,
    };
    let shell = x.shell.as_ref().unwrap();
    let view = match frame {
        FrameInput::Hold => return None,
        FrameInput::Tab(_) => None,
        FrameInput::Root if shown && x.surfaces.front == Front::Tab && !page => {
            Some(x.surfaces.tabs.current().unwrap().notice())
        }
        FrameInput::Root => Some(x.keyboard.view(shell, 0)),
    };
    let place = |menu: &Menu| menu_layout(menu, size, cell, scale);
    if x.keyboard.page.floats() && x.surfaces.widget().is_none() {
        let keys = (x.keyboard.layout(0), None);
        let under = x.surfaces.preferences_parent.as_ref();
        x.keyboard
            .page
            .draw_floating(shell, under, keys, (size, cell, scale), |_, _| {
                FrameOutcome::Presented
            });
    }
    let layout = x.surfaces.widget().map(place);
    x.widget_pointer.presented(&x.surfaces, layout);
    x.scene_frame_done(FrameOutcome::Presented, tab);
    x.program_shown(0);
    let labels: Vec<_> = x.surfaces.tabs.order.iter().map(|s| s.label()).collect();
    // As `Surfaces::draw_chrome` puts them together.
    let columns = (size.0 / cell.width) as usize - 2;
    let (prompt, ..) = x.surfaces.fields(columns, x.pointer.focus);
    let address = x.surfaces.address.as_ref();
    let suggestions = address.map(|a| a.suggestions()).unwrap_or_default();
    let front = x.surfaces.front == Front::Tab;
    let status = x.surfaces.tabs.as_ref().filter(|_| front);
    let status = status.and_then(Tab::status);
    let blocks = x.surfaces.row_blocks();
    let items: Vec<Vec<_>> = blocks
        .iter()
        .map(|block| block.items.iter().map(|item| item.drawn()).collect())
        .collect();
    let right: Vec<_> = blocks
        .iter()
        .zip(&items)
        .map(|(block, items)| xiu_render::RowBlock {
            ground: block.ground,
            items,
        })
        .collect();
    let hint = x.surfaces.hint(&x.widget_pointer, x.pointer.focus);
    let bars = TabBars {
        tabs: &labels,
        active: x.surfaces.marked(shown),
        news: x.surfaces.news,
        address: prompt.as_deref(),
        suggestions: &suggestions,
        chosen: address.and_then(|a| a.chosen()),
        message: x
            .surfaces
            .message
            .as_deref()
            .or(x.surfaces.page_notice.as_deref())
            .or(status)
            .or(x.tip()),
        sign: x.surfaces.sign.as_ref().map(|(sign, _)| sign.as_str()),
        hint: hint.as_ref().map(|(stop, text)| (*stop, text.as_str())),
        focus: x.pointer.focus.current(),
        right: &right,
    };
    let bars = TabHits::new(size, cell, scale, at, bars);
    x.widget_pointer.bars = bars.clone();
    let grid = Grid {
        cell,
        margins: edge,
        cols,
        rows,
    };
    let frame = Frame {
        size,
        cell,
        scale,
        title,
        bars,
        panel: Some((Camera::new(size, Pose::FLAT).unwrap(), grid)),
    };
    x.publish_frame(view.as_ref(), &frame, 0);
    frame.panel
}

pub(in crate::window) fn show(x: &mut Ui) {
    show_at(x, 1.);
}

fn connected(mut x: Ui) -> Ui {
    x.surfaces.access.connect();
    show(&mut x);
    x.surfaces.access.take_changes();
    x
}

pub(super) fn root() -> Ui {
    connected(empty_ui(WakeSender::new((), |_, _| true)))
}

/// Tabs 1, 2 ... with the last one in front.
fn tabs(all: &mut [Option<Harness>]) -> (Ui, Vec<Harness>) {
    let mut x = empty_ui(WakeSender::new((), |_, _| true));
    x.surfaces.attempted = true;
    x.surfaces.front = Front::Tab;
    let mut kept = Vec::new();
    for h in all {
        let mut h = h.take().unwrap();
        let spare = Harness::numbered(h.tab.id, Kind::Linux).tab;
        x.surfaces.tabs.push("shell://", "Shell");
        x.surfaces.attach(std::mem::replace(&mut h.tab, spare));
        kept.push(h);
    }
    x.transfer_owner();
    (connected(x), kept)
}

fn two() -> (Ui, Vec<Harness>) {
    tabs(&mut [1, 2].map(|n| Some(Harness::numbered(n, Kind::Linux))))
}

pub(in crate::window) fn tree(x: &Ui) -> Arc<Tree> {
    x.surfaces.access.tree().unwrap().clone()
}

fn text(x: &mut Ui) -> String {
    show(x);
    tree(x).as_text()
}

fn node(x: &Ui, role: Role, name: &str) -> Node {
    let tree = tree(x);
    let found = tree
        .nodes
        .iter()
        .find(|n| n.role == role && n.name == name)
        .cloned();
    found.unwrap_or_else(|| panic!("no {role:?} {name:?} in\n{}", tree.as_text()))
}

fn focus(x: &Ui) -> String {
    let tree = tree(x);
    let n = tree.focus.and_then(|id| tree.get(id));
    n.map_or("nothing".into(), |n| n.name.clone())
}

/// `Xiu::dispatch_widget` and `Xiu::act` need an event loop. The same choices, for both ways.
fn finish(x: &mut Ui, step: Step) -> &'static str {
    let mut did = "";
    match step {
        Step::Nothing => return "nothing",
        Step::Raise => return "raise",
        Step::Done => {}
        Step::Control(Action_::Menu) => x.open_menu(),
        Step::Control(Action_::ToggleOverlay) => {
            x.shell.as_mut().unwrap().toggle_overlay();
        }
        Step::Control(Action_::Close) => {
            x.request_next_close(CloseTarget::Window);
        }
        Step::Control(Action_::Minimise) => did = "minimise",
        Step::Control(Action_::MaximiseRestore) => did = "maximise",
        Step::Control(_) => unreachable!(),
        Step::Widget(outcome) if x.html_answer(outcome) || x.program_answer(5000, outcome) => {}
        Step::Widget(outcome) => match x.window_choice(outcome) {
            Some(menu::Action::CloseWindow) => {
                x.request_next_close(CloseTarget::Window);
            }
            Some(menu::Action::Root) => x.choose(ROOT),
            Some(menu::Action::NewTab) => x.ask_address(),
            Some(menu::Action::ToggleText) => {
                x.shell.as_mut().unwrap().toggle_overlay();
            }
            Some(_) => {}
            None => x.answer_widget(0, outcome),
        },
    }
    x.sync_surfaces();
    did
}

fn typed(name: &str, mods: ModifiersState) -> Stroke {
    let letter = name.chars().count() == 1;
    let code = if letter && name.as_bytes()[0].is_ascii_digit() {
        format!("Digit{name}")
    } else if letter {
        format!("Key{}", name.to_uppercase())
    } else {
        name.into()
    };
    Stroke {
        mods,
        text: (letter && mods.is_empty()).then(|| name.into()),
        ..stroke(&code, name)
    }
}

/// A key press and its release on the route of `Xiu::key`.
pub(super) fn press(x: &mut Ui, name: &str, mods: ModifiersState) -> &'static str {
    let key = typed(name, mods);
    let (_, exclusive, alternate) = x.key_state(0);
    x.message_read();
    if !exclusive
        && !x.keyboard.page.active()
        && x.surfaces.owner().is_none()
        && let Some(outcome) = x.ring_key(&key)
    {
        return finish(x, outcome.action.map_or(Step::Done, Step::Control));
    }
    let host = tabs::Launchers::native();
    let step = match x.route_stroke(&key, exclusive, alternate) {
        TabKey::Widget => Step::Widget(x.surfaces.widget_key(
            &key,
            0,
            x.widget_pointer.layout.as_ref(),
        )),
        TabKey::Toggle => Step::Control(Action_::ToggleOverlay),
        TabKey::Control(symbol) => ring::pressed(symbol)
            .action
            .map_or(Step::Done, Step::Control),
        route => {
            match route {
                TabKey::Find => x.find_key(&key),
                TabKey::Menu => x.key_menu(0),
                TabKey::Mark => x.mark_key(&key),
                TabKey::Paste => x.paste_clipboard(0),
                TabKey::Consumed => {}
                TabKey::Address => {
                    let starts = name == "Enter" && !text(x).contains("Field \"Name");
                    assert!(!starts, "would start a session");
                    x.address_key(&key, &host);
                }
                TabKey::NewTab => x.ask_address(),
                TabKey::Switch => x.cycle(mods.shift_key(), true),
                TabKey::Console => x.choose(CONSOLE),
                TabKey::Commands => x.switch_root(),
                TabKey::Select(n) => x.tab_request(xiu_command::TabRequest::Select(n), true, &host),
                TabKey::Close => {
                    x.request_next_close(CloseTarget::Tab);
                }
                TabKey::Scroll(motion) => x.surfaces.tabs.as_mut().unwrap().scroll(motion),
                TabKey::Program => {
                    x.program_stroke(0, &key);
                }
                TabKey::Page | TabKey::Root => {
                    let shell = x.shell.as_mut().unwrap();
                    if let Route::Host = x.keyboard.route(shell, &key, 0) {
                        let key = match name {
                            "Enter" => EditorKey::Enter,
                            "PageUp" => EditorKey::PageUp,
                            "PageDown" => EditorKey::PageDown,
                            "Backspace" => EditorKey::Backspace,
                            text => EditorKey::Text(text.into()),
                        };
                        commands::key(&mut x.keyboard, shell, key, 0);
                    }
                }
                other => unreachable!("{other:?}"),
            }
            Step::Done
        }
    };
    let did = finish(x, step);
    let up = Stroke {
        pressed: false,
        ..key
    };
    let _ = x.route_stroke(&up, false, false);
    did
}

fn ask_id(x: &mut Ui, id: Id, action: Action) -> &'static str {
    let step = x.access_step(0, id, action);
    finish(x, step)
}

pub(super) fn ask(x: &mut Ui, role: Role, name: &str, action: Action) -> &'static str {
    let id = node(x, role, name).id;
    ask_id(x, id, action)
}

/// The controls while keys can go to them, while a page has the keys, and behind a question.
const FREE: &str = r#"Window "Liminal 修" +focus
  Switch "Show text" on +press +focus
  Button "Minimise" +press +focus
  Button "Maximise" +press +focus
  Button "Close" +press +focus
  Button "Menu" opens +press +focus
  Label "two"
"#;
const CLICKED: &str = r#"Window "Liminal 修" +focus
  Switch "Show text" on +press
  Button "Minimise" +press
  Button "Maximise" +press
  Button "Close" +press
  Button "Menu" opens +press
  Label "two"
"#;
const BEHIND: &str = r#"Window "Liminal 修" +focus
  Switch "Show text" on +press
  Button "Minimise" disabled
  Button "Maximise" disabled
  Button "Close" +press
  Button "Menu" disabled opens
  Label "two"
"#;
const TABS: &str = r#"  Button "Console" (not selected, not started, shell://) +press
  TabList "Tabs"
    Tab "one" (running, shell://) +select
      Button "Close one" +press
    Tab "two" (running, shell://) selected +select
      Button "Close two" +press
"#;
const TABS_BEHIND: &str = r#"  Button "Console" (not selected, not started, shell://) disabled
  TabList "Tabs"
    Tab "one" (running, shell://) disabled
      Button "Close one" disabled
    Tab "two" (running, shell://) disabled selected
      Button "Close two" disabled
"#;
/// While the line of an address has the row's place.
const TABS_COVERED: &str = r#"  Button "Console" (not selected, not started, shell://) unseen +press
  TabList "Tabs" unseen
    Tab "one" (running, shell://) unseen +select
      Button "Close one" unseen +press
    Tab "two" (running, shell://) selected unseen +select
      Button "Close two" unseen +press
"#;
const NEW: &str = "  Button \"New tab\" <Ctrl+Shift+T> +press\n";
const NEW_BEHIND: &str = "  Button \"New tab\" <Ctrl+Shift+T> disabled\n";

pub(super) fn feed(h: &Harness, x: &mut Ui, bytes: &[u8]) {
    h.output.send(bytes.to_vec()).unwrap();
    recv(&h.wakes);
    let id = x.surfaces.tabs.order.iter().map(|s| s.id);
    for id in id.collect::<Vec<_>>() {
        x.tab_wake(id);
    }
}

/// Two tabs with a title and some text each.
pub(super) fn named() -> (Ui, Vec<Harness>) {
    let (mut x, h) = two();
    feed(&h[0], &mut x, b"\x1b]2;one\x07behind");
    feed(&h[1], &mut x, b"\x1b]2;two\x07front");
    // The row names a tab by the program that was found in it.
    for (slot, program) in x.surfaces.tabs.order.iter_mut().zip(["one", "two"]) {
        slot.set_program(Some(program));
    }
    show(&mut x);
    x.surfaces.access.take_changes();
    (x, h)
}

fn same(x: &mut Ui, parts: &[&str]) {
    let (is, want) = (text(x), parts.concat());
    assert_eq!(is, want, "\nis:\n{is}\nshould be:\n{want}");
    // What a node does not offer, it does not do.
    for n in &tree(x).nodes {
        for action in [
            Action::Press,
            Action::Select,
            Action::Focus,
            Action::SetValue("x".into()),
            Action::Scroll(Motion::Top),
        ] {
            if !n.allows.has(action.kind()) {
                let step = x.access_step(0, n.id, action.clone());
                assert_eq!(step, Step::Nothing, "{}", n.name);
            }
        }
    }
}

#[test]
fn a_terminal_with_its_search_field_and_the_address_field() {
    let (mut x, h) = named();
    let quiet = "  >Document \"two\" +focus text \"front\"\n";
    same(&mut x, &[FREE, TABS, quiet, NEW]);
    press(&mut x, "f", BOTH);
    let field = "  >Field \"Find\" = \"\" at 0 +focus +set\n";
    let under = "  Document \"two\" text \"front\"\n";
    // It has the place of the title.
    let free = FREE.replace("Label \"two\"", "Label \"two\" unseen");
    same(&mut x, &[&free, field, TABS, under, NEW]);
    feed(&h[1], &mut x, b" front front");
    for c in ["f", "r", "o"] {
        press(&mut x, c, NONE);
    }
    press(&mut x, "Enter", NONE);
    press(&mut x, "ArrowLeft", BOTH);
    let field = "  >Field \"Find\" = \"fro\" at 0 selected 0..3 (2 of 3) +focus +set\n";
    let under = "  Document \"two\" text \"front front front\"\n";
    same(&mut x, &[&free, field, TABS, under, NEW]);
    press(&mut x, "z", NONE);
    let field = "  >Field \"Find\" = \"z\" at 1 (no matches) +focus +set\n";
    same(&mut x, &[&free, field, TABS, under, NEW]);
    press(&mut x, "Escape", NONE);
    press(&mut x, "t", BOTH);
    let field = "  >Field \"URL or profile\" = \"\" at 0 (Enter opens default) +focus +set\n";
    let profiles = "  Menu \"Profiles\"\n    MenuItem \"default\" +press\n";
    same(&mut x, &[FREE, TABS_COVERED, under, field, profiles]);
    x.address_ime(&Ime::Commit("修x".into()));
    let field = "  >Field \"URL or profile\" = \"修x\" at 2 +focus +set\n";
    same(&mut x, &[FREE, TABS_COVERED, under, field]);
    // The bar shows the refusal in place of the address, and so does the tree.
    x.address_ime(&Ime::Commit("a\nb".into()));
    let field = "  >Field \"URL or profile\" = \"\" (URL refused. Enter one address without control \
                 characters.) failed +focus +set\n";
    same(&mut x, &[FREE, TABS_COVERED, under, field]);
}

#[test]
fn the_menu_its_panels_and_help() {
    let (mut x, _h) = named();
    let under = "  Document \"two\" text \"front\"\n";
    x.open_menu();
    let menu = r#"  Menu "Menu" modal
    >MenuItem "Commands of Xiu" +press +focus
    MenuItem "View" opens +press +focus
    MenuItem "Help" +press +focus
    MenuItem "Sessions & Preferences" +press +focus
    MenuItem "New tab…" +press +focus
    MenuItem "Close window" +press +focus
"#;
    same(&mut x, &[BEHIND, TABS_BEHIND, under, NEW_BEHIND, menu]);
    let menu_alone = &menu.replace(">MenuItem \"Com", "MenuItem \"Com").replace(
        "    MenuItem \"View\" opens",
        "    >MenuItem \"View\" opens",
    );
    press(&mut x, "v", NONE);
    press(&mut x, "ArrowRight", NONE);
    // The menu stays, under its submenu: its rows are told without the keys, and the row that
    // leads on as open.
    let below = |open: &str| {
        let rows = [
            "Commands of Xiu",
            "View",
            "Help",
            "Sessions & Preferences",
            "New tab…",
            "Close window",
        ];
        let mut said = String::from("  Menu \"Menu\"\n");
        for row in rows {
            let state = match (row == open, row == "View") {
                (true, _) => " opens expanded",
                (false, true) => " opens",
                (false, false) => "",
            };
            said += &format!("    MenuItem {row:?}{state}\n");
        }
        said
    };
    let view = r#"  Menu "View" modal
    >MenuItem "Show/hide text" +press +focus
    Switch "Frames a second" off +press +focus
"#;
    let parent = below("View");
    same(
        &mut x,
        &[BEHIND, TABS_BEHIND, under, NEW_BEHIND, &parent, view],
    );
    let (menu, view) = (node(&x, Role::Menu, "Menu"), node(&x, Role::Menu, "View"));
    assert!(!menu.state.modal && view.state.modal);
    // each where it is drawn: the submenu beside its row, on the parent's edge
    let (was, is) = (menu.area.unwrap(), view.area.unwrap());
    assert!(is.0.0 > was.0.0 && is.0.0 < was.1.0 && is.1.0 > was.1.0);
    let row = node(&x, Role::MenuItem, "View");
    assert_eq!(row.state.expanded, Some(true));
    assert_eq!(row.area.unwrap().0.1, is.0.1);
    press(&mut x, "Escape", NONE);
    same(
        &mut x,
        &[BEHIND, TABS_BEHIND, under, NEW_BEHIND, menu_alone],
    );
    press(&mut x, "h", NONE);
    press(&mut x, "Enter", NONE);
    press(&mut x, "End", NONE);
    let last = xiu_core::shell::help_lines().pop().unwrap();
    let cut: String = last.chars().take(71).collect();
    let cut = if last.chars().count() > 72 {
        cut + "…"
    } else {
        last
    };
    let help = format!(
        "  Dialog \"Help\" modal +scroll\n    Label {cut:?}\n    >Button \"OK\" +press +focus\n"
    );
    let parent = below("Help");
    same(
        &mut x,
        &[BEHIND, TABS_BEHIND, under, NEW_BEHIND, &parent, &help],
    );
}

/// Numbers that change twice a second would be read out without end. They are a picture for the eye only.
#[test]
fn the_frames_a_second_are_not_read_aloud() {
    let (mut x, _h) = named();
    let without = text(&mut x);
    x.toggle_frames();
    assert!(x.frame_begins().is_some(), "the figure is on");
    assert_eq!(text(&mut x), without);
}

#[test]
fn a_terminals_menu_says_what_is_on_and_why_a_command_is_not_there() {
    let (mut x, h) = named();
    let under = "  Document \"two\" text \"front\"\n";
    x.terminal_menu(0, (48., 72.), None);
    let menu = r#"  Menu "Terminal menu" modal
    MenuItem "Copy" (no selection) disabled
    MenuItem "Paste" +press +focus
    >MenuItem "Select all" +press +focus
    MenuItem "Find" <Ctrl+Shift+F> +press +focus
    Switch "Row times" off +press +focus
    Switch "OSC 52 clipboard writes" off +press +focus
    MenuItem "Clear" +press +focus
    MenuItem "Menu" opens +press +focus
"#;
    same(&mut x, &[BEHIND, TABS_BEHIND, under, NEW_BEHIND, menu]);
    assert_eq!(ask(&mut x, Role::Switch, "Row times", Action::Press), "");
    x.terminal_menu(0, (48., 72.), None);
    show(&mut x);
    let times = node(&x, Role::Switch, "Row times");
    assert_eq!(times.state.checked, Some(true));
    assert!(h[1].writes.try_recv().is_err());
}

#[test]
fn questions_are_dialogs_with_their_words_and_answers() {
    let (mut x, h) = named();
    let under = "  Document \"two\" text \"front\"\n";
    x.paste_in_tab(0, "one\ntwo");
    let paste = r#"  Dialog "Paste 2 lines? one" modal
    Label "Paste 2 lines?\none"
    Button "Paste" +press +focus
    >Button "Cancel" +press +focus
"#;
    let asks = TABS_BEHIND.replace("\"two\" (running", "\"two\" (asks");
    same(&mut x, &[BEHIND, &asks, under, NEW_BEHIND, paste]);
    // What does not fit is not drawn, and it is not told either.
    let long = format!("{}SECRET\ntwo", "x".repeat(80));
    x.paste_in_tab(0, &long);
    let is = text(&mut x);
    assert!(is.contains("xxx…") && !is.contains("SECRET"), "{is}");
    press(&mut x, "Escape", NONE);
    *h[1].running.lock().unwrap() = None;
    press(&mut x, "w", BOTH);
    show(&mut x);
    let is = tree(&x);
    let panel = is.nodes.iter().find(|n| n.state.modal).unwrap();
    assert_eq!(panel.role, Role::Dialog);
    let words = is.get(panel.children[0]).unwrap();
    assert_eq!((words.role, &words.name), (Role::Label, &panel.name));
    let answers = &panel.children[1..];
    assert!(answers.len() > 1);
    let answer = |id: &Id| is.get(*id).unwrap();
    assert!(answers.iter().all(|id| answer(id).role == Role::Button));
    assert_eq!(answer(answers.last().unwrap()).name, "Cancel");
}

#[test]
fn preferences_are_names_and_values_and_the_editor_is_a_field() {
    let (mut x, _h) = named();
    x.open_preferences();
    let page = r#"  Page "Sessions & Preferences"
    >Setting "Profile" = "default" +press +focus
      Button "Profile, previous" disabled
      Button "Profile, next" disabled
    Setting "Name" = "default" +press +focus
    Setting "Session URL" = "shell://" +press +focus
    Setting "Program" = "Standard shell" +press +focus
    Setting "Starting folder" = "Home" +press +focus
    Setting "Keyboard layout" = "System" +press +focus
      Button "Keyboard layout, previous" +press
      Button "Keyboard layout, next" +press
    Setting "Colour scheme" = "Window" +press +focus
      Button "Colour scheme, previous" +press
      Button "Colour scheme, next" +press
    Setting "See-through" = "100 % (solid)" +press +focus
    Setting "Scrollback" = "10000 rows" +press +focus
    Switch "Bell" on +press +focus
    Setting "Default profile" = "default" +press +focus
    Setting "Startup tabs" = "None" +press +focus
    Setting "Row of tabs" = "bottom" unseen +press +focus
      Button "Row of tabs, previous" unseen +press
      Button "Row of tabs, next" unseen +press
    Setting "Right click" = "Menu" unseen +press +focus
      Button "Right click, previous" unseen +press
      Button "Right click, next" unseen +press
    Setting "New tabs" = "Session options" unseen +press +focus
      Button "New tabs, previous" unseen +press
      Button "New tabs, next" unseen +press
    Switch "Last sessions" on unseen +press +focus
    Switch "Ask before quitting while programs run" off unseen +press +focus
    Setting "Keyboard" = "Layout chart and key scanner" unseen +press +focus
    Button "New profile…" unseen +press +focus
    Button "Delete default…" unseen +press +focus
    Button "Done" unseen +press +focus
"#;
    same(&mut x, &[CLICKED, TABS_BEHIND, page, NEW_BEHIND]);
    // A reader goes both ways, and an arrow that leads nowhere is off.
    ask(&mut x, Role::Setting, "See-through", Action::Press);
    show(&mut x);
    let opacity = |x: &Ui| node(x, Role::Setting, "Opacity").value.unwrap();
    let more = node(&x, Role::Button, "Opacity, more").allows;
    assert!(!more.has(Action::Press.kind()));
    for (name, value) in [
        ("Opacity, less", "95 %"),
        ("Opacity, less", "90 %"),
        ("Opacity, more", "95 %"),
    ] {
        ask(&mut x, Role::Button, name, Action::Press);
        show(&mut x);
        assert_eq!(opacity(&x), value);
    }
    press(&mut x, "Escape", NONE);
    press(&mut x, "Home", NONE);
    press(&mut x, "Enter", NONE);
    press(&mut x, "ArrowDown", NONE);
    let page = r#"  Page "Font & size"
    Message "Enter changes a setting   ·   Esc goes back"
    Setting "Profile" = "default" +press +focus
      Button "Profile, previous" disabled
      Button "Profile, next" disabled
    >Setting "Font" = "Automatic" +press +focus
    Setting "Size" = "16 px (default)" +press +focus
    Setting "Line height" = "130%" +press +focus
    Setting "Letter spacing" = "0 px" +press +focus
    Setting "Padding" = "6 px" +press +focus
    Button "Back" +press +focus
"#;
    same(&mut x, &[CLICKED, TABS_BEHIND, page, NEW_BEHIND]);
    press(&mut x, "ArrowDown", NONE);
    press(&mut x, "Enter", NONE);
    press(&mut x, "7", NONE);
    let page = r#"  Page "Font size"
    Message "Enter 8 to 64 px. Empty uses the default."
    >Field "Font size" = "7" at 1 +focus +set
    Button "Save" +press +focus
    Button "Cancel" +press +focus
"#;
    same(&mut x, &[CLICKED, TABS_BEHIND, page, NEW_BEHIND]);
    x.surfaces.access.take_changes();
    press(&mut x, "Enter", NONE);
    show(&mut x);
    let refused = x.surfaces.access.take_changes();
    assert!(
        matches!(&refused[..], [Change::Message(_, why)] if why.contains("8")),
        "{refused:?}"
    );
}

#[test]
fn the_keyboard_page_and_its_menu_offer_what_they_draw() {
    let (mut x, _h) = named();
    x.keyboard.menu();
    let page = r#"  Page "Menu" text "Menu\n[Keyboard]  Sessions & Preferences"
    >Button "Keyboard" +press
    Button "Sessions & Preferences" +press
"#;
    same(&mut x, &[CLICKED, TABS_BEHIND, page, NEW_BEHIND]);
    press(&mut x, "Enter", NONE);
    show(&mut x);
    assert_eq!(focus(&x), "System");
    assert_eq!(ask(&mut x, Role::Choice, "UK", Action::Select), "");
    show(&mut x);
    assert_eq!(focus(&x), "UK");
    let chosen = |x: &Ui, name| node(x, Role::Choice, name).state.selected;
    assert_eq!(chosen(&x, "UK"), Some(true));
    assert_eq!(chosen(&x, "System"), Some(false));
    press(&mut x, "ArrowLeft", NONE);
    show(&mut x);
    assert_eq!(focus(&x), "US-International");
}

#[test]
fn the_lines_of_the_chart_of_the_keyboard_are_read_where_its_panel_shows_them() {
    for scale in [1., 2.] {
        let (mut x, _h) = named();
        x.keyboard.page.open_keyboard();
        x.transfer_owner();
        show_at(&mut x, scale);
        // The panel lies on the text, in the middle of the window, not in its place.
        let page = node(&x, Role::Page, "Keyboard");
        let ((l, t), (r, b)) = page.area.expect("the panel has its place");
        assert!(l > 0. && t > 0., "{:?}", page.area);
        // Its first letter is read under the heading, where the first label is drawn.
        let lines = page.text.as_ref().expect("the lines are the page's text");
        let first = lines.rectangle(0).unwrap();
        assert!(
            l < first.0.0 && first.1.0 <= r,
            "{first:?} in {:?}",
            page.area
        );
        assert!(t + 16. * scale <= first.0.1 && first.1.1 <= b, "{first:?}");
        let label = node(&x, Role::Choice, "System").area.unwrap();
        assert_eq!(label.0, first.0, "scale {scale}");
    }
}

#[test]
fn root_a_tab_that_failed_messages_and_hidden_text() {
    let (mut x, h) = named();
    press(&mut x, "x", BOTH);
    assert_eq!(x.surfaces.active_id(), ROOT);
    x.surfaces.message = Some("Tab unknown".into());
    // Neither a tab nor the console is in front.
    let tabs = TABS.replace(") selected", ")");
    let root = r#"  Document "Commands of Xiu" text "Liminal 修 \nλ ls"
    >Field "Command line" = "ls" at 1 +focus +set
  Message "Tab unknown"
  Button "New tab" <Ctrl+Shift+T> +press
"#;
    let shell = x.shell.as_mut().unwrap();
    shell.key(EditorKey::Text("ls".into()));
    shell.key(EditorKey::Left);
    let free = FREE.replace("\"two\"", "\"Commands of Xiu\"");
    same(&mut x, &[&free, &tabs, root]);

    x.select_id(2);
    h[1].output.send(Vec::new()).unwrap();
    h[1].exit.send(xiu_pty::Ended::Exit(0)).unwrap();
    while !x.surfaces.tabs.as_ref().unwrap().ended() {
        recv(&h[1].wakes);
        x.tab_wake(2);
    }
    show(&mut x);
    // A tab whose program ended is named by the shell that it was.
    let ended = node(&x, Role::Tab, "shell");
    assert!(ended.state.ended && !ended.state.failed && ended.state.selected == Some(true));
    let id = x.surfaces.tabs.push("ssh://dev@example.test", "SSH");
    show(&mut x);
    let failed = node(&x, Role::Tab, "SSH");
    let words = "remote, failed start, ssh://dev@example.test";
    assert!(failed.state.failed && failed.description == words);
    let document = tree(&x).document().unwrap().clone();
    let words = &document.text.as_ref().unwrap().content.text;
    assert!(words.contains("Press Enter to retry"), "{words}");
    assert_eq!(tree(&x).focus, Some(document.id));
    x.surfaces.remove_tab(id);

    x.shell.as_mut().unwrap().set_overlay(false);
    x.sync_surfaces();
    let hidden = FREE
        .replace("Window", ">Window")
        .replace("text\" on", "text\" off");
    // The row of tabs is the window's: it is told as before, and nothing of the text is.
    let ended = r#"    Tab "shell" (ended, shell://) selected ended +select
      Button "Close shell" +press
"#;
    let (first, _) = TABS.split_once("    Tab \"two\"").unwrap();
    same(&mut x, &[&hidden, first, ended, NEW]);
    // Once it was never brought up, one line says how. λ is in front, and not marked while its text is not seen.
    x.surfaces.tip = true;
    x.select_id(CONSOLE);
    let is = text(&mut x);
    let tip = "Message \"λ or Ctrl+Shift+` shows the shell\"";
    assert!(is.contains(tip) && is.contains("\"Console\" (not selected"));
    assert!(!is.contains("Document"), "{is}");
    assert_eq!(ask(&mut x, Role::Button, "Console", Action::Press), "");
    let is = text(&mut x);
    assert!(x.shown() && is.contains("\"Console\" (selected"), "{is}");
    assert!(is.contains("Document") && !is.contains("shows the shell"));
    x.shell.as_mut().unwrap().set_overlay(false);
    assert!(!text(&mut x).contains("shows the shell"), "once is enough");
}

#[test]
fn without_the_windows_focus_no_text_is_told_and_nothing_has_the_keys() {
    let (mut x, _h) = named();
    let before = tree(&x);
    x.focus_lost();
    // At once: a covered window draws no frame that could take the text back.
    let after = tree(&x);
    assert_eq!((after.focus, after.document().is_some()), (None, false));
    assert_eq!(x.surfaces.access.take_changes(), [Change::Focus(None)]);
    assert!(before.document().is_some(), "a tree does not change");
    let controls = FREE.replace(" +focus", "").replacen('\n', " +focus\n", 1);
    let document = "  Document \"two\"\n";
    same(&mut x, &[&controls, TABS, document, NEW]);
    assert_eq!(
        ask(&mut x, Role::Window, "Liminal 修", Action::Focus),
        "raise"
    );
    x.focused = true;
    show(&mut x);
    // It is in front already.
    assert_eq!(
        ask(&mut x, Role::Window, "Liminal 修", Action::Focus),
        "nothing"
    );
    x.select_id(ROOT);
    show(&mut x);
    assert!(tree(&x).document().is_some());
    x.focus_lost();
    let after = tree(&x);
    assert_eq!((after.focus, after.document().is_some()), (None, false));
    show(&mut x);
    assert!(tree(&x).document().is_none(), "Root has text too");
    x.select_id(2);
    show(&mut x);
    x.surfaces.access.take_changes();
    x.focused = true;
    show(&mut x);
    let document = tree(&x).document().unwrap().id;
    assert_eq!(
        x.surfaces.access.take_changes(),
        [Change::State(document), Change::Focus(Some(document))]
            .into_iter()
            .filter(|c| matches!(c, Change::Focus(_)))
            .collect::<Vec<_>>()
    );
}

#[test]
fn the_focused_node_follows_the_keys_over_every_surface() {
    let (mut x, h) = named();
    let walk = |x: &mut Ui, steps: &[(&str, ModifiersState, &str)]| {
        for &(key, mods, want) in steps {
            press(x, key, mods);
            show(x);
            assert_eq!(focus(x), want, "after {key}");
        }
    };
    walk(
        &mut x,
        &[
            ("F6", BOTH, "Show text"),
            ("Tab", NONE, "Minimise"),
            ("ArrowRight", NONE, "Maximise"),
            ("End", NONE, "Menu"),
            ("Enter", NONE, "Commands of Xiu"),
            ("ArrowUp", NONE, "Close window"),
            ("v", NONE, "View"),
            ("ArrowRight", NONE, "Show/hide text"),
            ("Escape", NONE, "View"),
            ("s", NONE, "Sessions & Preferences"),
            ("Enter", NONE, "Profile"),
            ("ArrowDown", NONE, "Name"),
            ("Enter", NONE, "Profile name"),
            ("ArrowDown", NONE, "Save"),
            ("Escape", NONE, "Name"),
            ("Escape", NONE, "Sessions & Preferences"),
            ("Escape", NONE, "Menu"),
            ("Escape", NONE, "two"),
            ("f", BOTH, "Find"),
            ("F6", BOTH, "Show text"),
            ("Escape", NONE, "Find"),
            ("Escape", NONE, "two"),
            ("t", BOTH, "URL or profile"),
            ("Escape", NONE, "two"),
            ("x", BOTH, "Command line"),
            ("x", BOTH, "two"),
            ("Tab", CTRL, "Shell"),
            ("x", BOTH, "Command line"),
            ("Tab", CTRL, "Shell"),
            ("Tab", CTRL, "one"),
        ],
    );
    // The program under the questions got none of it.
    assert!(h.iter().all(|h| h.writes.try_recv().is_err()));
    x.paste_in_tab(0, "a\nb");
    walk(
        &mut x,
        &[("ArrowUp", NONE, "Paste"), ("Escape", NONE, "one")],
    );
}

/// Does the same thing by a node and by keys, from the same start, and compares all of the tree.
#[test]
fn an_action_does_what_the_keys_do() {
    type Start = fn(&mut Ui);
    type Case = (
        Start,
        Role,
        &'static str,
        Action,
        &'static [(&'static str, ModifiersState)],
    );
    use Action::{Focus, Press, Scroll, Select};
    let none: Start = |_| {};
    let menu: Start = |x| x.open_menu();
    let help: Start = |x| {
        x.open_menu();
        press(x, "h", NONE);
        press(x, "Enter", NONE);
    };
    let paste: Start = |x| x.paste_in_tab(0, "a\nb");
    let find: Start = |x| {
        x.open_find();
        press(x, "o", NONE);
    };
    let ask_find: Start = |x| {
        x.open_find();
        press(x, "F6", BOTH);
    };
    let at_controls: Start = |x| {
        press(x, "F6", BOTH);
    };
    let context: Start = |x| x.terminal_menu(0, (40., 60.), None);
    let prefs: Start = |x| x.open_preferences();
    let editor: Start = |x| {
        x.open_preferences();
        press(x, "ArrowDown", NONE);
        press(x, "Enter", NONE);
    };
    let keyboard: Start = |x| {
        x.keyboard.page.open_keyboard();
        x.transfer_owner();
    };
    let to_root: Start = |x| x.select_id(ROOT);
    let cases: &[Case] = &[
        (none, Role::Button, "Console", Press, &[("Tab", CTRL)]),
        (none, Role::Tab, "one", Select, &[("Tab", BOTH)]),
        (none, Role::Button, "Close two", Press, &[("w", BOTH)]),
        (none, Role::Button, "New tab", Press, &[("t", BOTH)]),
        (
            none,
            Role::Switch,
            "Show text",
            Press,
            &[("F6", BOTH), ("Enter", NONE), ("Escape", NONE)],
        ),
        (none, Role::Switch, "Show text", Focus, &[("F6", BOTH)]),
        (
            none,
            Role::Button,
            "Close",
            Focus,
            &[("F6", BOTH), ("End", NONE), ("ArrowLeft", NONE)],
        ),
        (
            at_controls,
            Role::Document,
            "two",
            Focus,
            &[("Escape", NONE)],
        ),
        (ask_find, Role::Field, "Find", Focus, &[("Escape", NONE)]),
        (
            none,
            Role::Document,
            "two",
            Scroll(Motion::PageUp),
            &[("PageUp", ModifiersState::SHIFT)],
        ),
        (
            none,
            Role::Document,
            "two",
            Scroll(Motion::Top),
            &[("Home", BOTH)],
        ),
        (
            menu,
            Role::MenuItem,
            "View",
            Press,
            &[("v", NONE), ("Enter", NONE)],
        ),
        (menu, Role::MenuItem, "Help", Focus, &[("h", NONE)]),
        (
            menu,
            Role::MenuItem,
            "Sessions & Preferences",
            Press,
            &[("s", NONE), ("Enter", NONE)],
        ),
        (
            menu,
            Role::MenuItem,
            "New tab…",
            Press,
            &[("n", NONE), ("Enter", NONE)],
        ),
        (
            help,
            Role::Dialog,
            "Help",
            Scroll(Motion::PageDown),
            &[("PageDown", NONE)],
        ),
        (
            help,
            Role::Dialog,
            "Help",
            Scroll(Motion::Lines(-2)),
            &[("ArrowDown", NONE), ("ArrowDown", NONE)],
        ),
        (help, Role::Button, "OK", Press, &[("Enter", NONE)]),
        (paste, Role::Button, "Cancel", Press, &[("Escape", NONE)]),
        (
            paste,
            Role::Button,
            "Paste",
            Press,
            &[("ArrowUp", NONE), ("Enter", NONE)],
        ),
        (
            context,
            Role::MenuItem,
            "Find",
            Press,
            &[("f", NONE), ("Enter", NONE)],
        ),
        (
            context,
            Role::MenuItem,
            "Clear",
            Press,
            &[("End", NONE), ("ArrowUp", NONE), ("Enter", NONE)],
        ),
        (
            context,
            Role::MenuItem,
            "Menu",
            Press,
            &[("End", NONE), ("Enter", NONE)],
        ),
        (
            prefs,
            Role::Switch,
            "Bell",
            Press,
            &[("b", NONE), ("Enter", NONE)],
        ),
        (prefs, Role::Button, "Done", Focus, &[("End", NONE)]),
        (
            prefs,
            Role::Button,
            "Delete default…",
            Press,
            &[("End", NONE), ("ArrowUp", NONE), ("Enter", NONE)],
        ),
        (editor, Role::Button, "Cancel", Press, &[("Escape", NONE)]),
        (keyboard, Role::Choice, "Colemak", Select, &[("End", NONE)]),
        (
            find,
            Role::Field,
            "Find",
            Action::SetValue("n".into()),
            &[("a", CTRL), ("n", NONE)],
        ),
        (
            find,
            Role::Field,
            "Find",
            Action::SetValue(String::new()),
            &[("Backspace", NONE)],
        ),
        (
            editor,
            Role::Field,
            "Profile name",
            Action::SetValue("w".into()),
            &[("a", CTRL), ("w", NONE)],
        ),
        (
            to_root,
            Role::Field,
            "Command line",
            Action::SetValue("h".into()),
            &[("h", NONE)],
        ),
    ];
    for (start, role, name, action, keys) in cases {
        let run = |by_node: bool| {
            let (mut x, h) = named();
            let lines: String = (0..40).map(|n| format!("\r\none {n}")).collect();
            feed(&h[1], &mut x, lines.as_bytes());
            start(&mut x);
            show(&mut x);
            let before = tree(&x).as_text();
            if by_node {
                assert_eq!(ask(&mut x, *role, name, action.clone()), "", "{name}");
            } else {
                for (key, mods) in *keys {
                    press(&mut x, key, *mods);
                    // As in the window, the next key sees what was drawn.
                    show(&mut x);
                }
            }
            let sent = match *name {
                "Paste" => vec![recv(&h[1].writes)],
                _ => h.iter().flat_map(|h| h.writes.try_iter()).collect(),
            };
            let after = text(&mut x);
            assert_ne!(before, after, "{name}: the case does nothing");
            // The scanner shows the keys themselves, which the other way does not press.
            let cut = |line: &str| line.split("Key scanner").next().unwrap().to_owned();
            let after = after.lines().map(cut).collect::<Vec<_>>().join("\n");
            (after, sent, x.surfaces.tabs.order.len())
        };
        let (node, keys) = (run(true), run(false));
        assert_eq!(node, keys, "{role:?} {name}:\n{}\n{}", node.0, keys.0);
    }
    let (mut x, _h) = named();
    for (name, did) in [("Minimise", "minimise"), ("Maximise", "maximise")] {
        assert_eq!(ask(&mut x, Role::Button, name, Action::Press), did);
    }
}

#[test]
fn an_action_can_do_nothing_that_a_click_or_a_key_could_not() {
    let (mut x, h) = named();
    let id = |x: &Ui, role, name| node(x, role, name).id;
    let (tab, close, new) = (
        id(&x, Role::Tab, "one"),
        id(&x, Role::Button, "Close one"),
        id(&x, Role::Button, "New tab"),
    );
    let document = tree(&x).document().unwrap().id;
    // The question came after the frame that offered all this.
    x.paste_in_tab(0, "a\nb");
    let menu_button = id(&x, Role::Button, "Menu");
    for (id, action) in [
        (tab, Action::Select),
        (close, Action::Press),
        (new, Action::Press),
        (menu_button, Action::Press),
        (menu_button, Action::Focus),
        (document, Action::Scroll(Motion::Top)),
        (document, Action::Focus),
    ] {
        assert_eq!(ask_id(&mut x, id, action), "nothing");
    }
    assert_eq!(x.surfaces.owner(), Some(Owner::Tab));
    show(&mut x);
    let paste = id(&x, Role::Button, "Paste");
    // Another paste asks again: the old answer is not one to the new question.
    x.paste_in_tab(1, "c\nd");
    assert_eq!(ask_id(&mut x, paste, Action::Press), "nothing");
    show(&mut x);
    assert_eq!(ask_id(&mut x, paste, Action::Press), "nothing");
    assert_ne!(id(&x, Role::Button, "Paste"), paste);
    assert!(h[1].writes.try_recv().is_err());
    assert_eq!(ask(&mut x, Role::Button, "Paste", Action::Press), "");
    assert_eq!(recv(&h[1].writes), b"c\rd");

    // Nodes that have gone, and actions that a node does not have.
    show(&mut x);
    assert_eq!(ask_id(&mut x, paste, Action::Press), "nothing");
    assert_eq!(ask_id(&mut x, 9999, Action::Press), "nothing");
    assert_eq!(ask_id(&mut x, tab, Action::Press), "nothing");
    assert_eq!(
        ask_id(&mut x, document, Action::SetValue("x".into())),
        "nothing"
    );
    x.surfaces.remove_tab(1);
    assert_eq!(ask_id(&mut x, tab, Action::Select), "nothing");
    assert_eq!(ask_id(&mut x, close, Action::Press), "nothing");
    assert!(x.surfaces.message.is_none());

    // An item that has been switched off since the frame.
    x.open_menu();
    show(&mut x);
    let help = id(&x, Role::MenuItem, "Help");
    let menu = x.surfaces.menu.as_mut().unwrap();
    let row = menu.items.iter().position(|i| i.name() == "Help").unwrap();
    menu.items[row].enabled = Err("not now");
    let focus = menu.focus;
    assert_eq!(ask_id(&mut x, help, Action::Focus), "nothing");
    assert_eq!(ask_id(&mut x, help, Action::Press), "nothing");
    assert_eq!(x.surfaces.menu.as_ref().unwrap().focus, focus);
    x.surfaces.menu = None;

    // In the alternate screen the program has the page keys.
    feed(&h[1], &mut x, &b"\r\nx".repeat(50));
    show(&mut x);
    x.surfaces
        .tabs
        .as_ref()
        .unwrap()
        .state
        .with(|s| s.term.advance(b"\x1b[?1049h"));
    let top = Action::Scroll(Motion::Top);
    assert_eq!(ask_id(&mut x, document, top), "nothing");
}

#[test]
fn a_request_for_the_keyboard_needs_its_question_in_full_also_from_a_reader() {
    let h = Harness::new(Kind::Linux);
    let mut x = connected(ui(h.tab));
    h.output
        .send(b"\x1b]20463;xiu-keyboard;1;scan\x07".to_vec())
        .unwrap();
    recv(&h.wakes);
    x.tab_wake(1);
    show(&mut x);
    let allow = node(&x, Role::Button, "Allow").id;
    let expected = Reserved::Keyboard;
    assert!(x.widget_pointer.shows_question(&x.surfaces, expected));
    let whole = x.widget_pointer.layout.clone();
    x.widget_pointer.layout.as_mut().unwrap().title_text.clear();
    ask_id(&mut x, allow, Action::Press);
    assert!(x.surfaces.widget().is_some());
    x.widget_pointer.layout = whole;
    x.focused = false;
    ask_id(&mut x, allow, Action::Press);
    assert!(x.surfaces.widget().is_some());
    x.focused = true;
    ask_id(&mut x, allow, Action::Press);
    assert!(x.surfaces.widget().is_none());
    assert!(recv(&h.writes).starts_with(b"#xiu-keyboard-v1 scan "));
}

#[test]
fn a_value_is_one_line_and_never_enters_it() {
    let mut x = root();
    let line = |x: &Ui| x.shell.as_ref().unwrap().input().0.to_owned();
    for bad in ["exit\n", "a\rb", "\u{1b}[A", "tab\tbed"] {
        let set = Action::SetValue(bad.into());
        assert_eq!(ask(&mut x, Role::Field, "Command line", set), "nothing");
    }
    let set = |text: &str| Action::SetValue(text.into());
    ask(&mut x, Role::Field, "Command line", set("修 e\u{301}"));
    assert_eq!(line(&x), "修 e\u{301}");
    show(&mut x);
    let field = node(&x, Role::Field, "Command line");
    assert_eq!(field.line.unwrap().caret, 4);
    // A composition has the keys: nothing is typed into the middle of it.
    x.ime_event(Ime::Preedit("か".into(), None));
    assert_eq!(
        ask(&mut x, Role::Field, "Command line", set("x")),
        "nothing"
    );
    show(&mut x);
    let field = node(&x, Role::Field, "Command line");
    assert_eq!(field.value.as_deref(), Some("修 e\u{301}"));
    x.ime_event(Ime::Preedit(String::new(), None));
    ask(&mut x, Role::Field, "Command line", set(""));
    assert_eq!(line(&x), "");
    x.ask_address();
    show(&mut x);
    ask(&mut x, Role::Field, "URL or profile", set("default"));
    show(&mut x);
    let field = node(&x, Role::Field, "URL or profile");
    assert_eq!(field.value.as_deref(), Some("default"));
    assert_eq!(
        ask(&mut x, Role::Field, "URL or profile", set("a\n")),
        "nothing"
    );
    // Setting a value starts no session. Enter stays the user's.
    assert!(x.surfaces.tabs.order.is_empty());
    assert_eq!(x.shell.as_ref().unwrap().lines().count(), 1);
}

#[test]
fn ids_stay_with_their_tabs_and_are_never_given_again() {
    let mut all: [_; 3] = [1, 2, 3].map(|n| Some(Harness::numbered(n, Kind::Linux)));
    let (mut x, _h) = tabs(&mut all);
    let of = |x: &Ui, key: Key| {
        let tree = tree(x);
        tree.nodes
            .iter()
            .find(|n| tree.key(n.id).unwrap().0 == key)
            .map(|n| n.id)
    };
    let keys = [
        Key::Tab(1),
        Key::CloseTab(1),
        Key::Tab(2),
        Key::Tab(3),
        Key::Tab(0),
    ];
    let ids = |x: &Ui| keys.map(|k| of(x, k));
    let before = ids(&x);
    let document = of(&x, Key::Document(3)).unwrap();
    x.surfaces.access.take_changes();
    x.surfaces.tabs.order.swap(0, 2);
    show(&mut x);
    assert_eq!(ids(&x), before);
    let list = of(&x, Key::Tabs).unwrap();
    assert_eq!(x.surfaces.access.take_changes(), [Change::Order(list)]);
    x.select_id(1);
    show(&mut x);
    assert_eq!(ids(&x), before);
    assert_eq!(of(&x, Key::Document(3)), None);
    x.select_id(3);
    show(&mut x);
    assert_eq!(of(&x, Key::Document(3)), Some(document));
    // Hidden text takes only the text out of the tree. The tabs are the same ones all the time.
    for on in [false, true] {
        x.shell.as_mut().unwrap().set_overlay(on);
        x.sync_surfaces();
        show(&mut x);
        assert_eq!(ids(&x), before);
        assert_eq!(of(&x, Key::Document(3)).is_some(), on);
    }
    assert_eq!(ids(&x), before);
    // The search field of a tab stays with it while another is in front.
    x.open_find();
    show(&mut x);
    let find = of(&x, Key::Find(3)).unwrap();
    x.select_id(1);
    show(&mut x);
    x.select_id(3);
    show(&mut x);
    assert_eq!(of(&x, Key::Find(3)), Some(find));
    press(&mut x, "Escape", NONE);
    show(&mut x);
    x.open_find();
    show(&mut x);
    assert_ne!(of(&x, Key::Find(3)), Some(find));
    x.surfaces.remove_tab(2);
    show(&mut x);
    assert_eq!(of(&x, Key::Tab(2)), None);
    assert_eq!(of(&x, Key::Tab(1)), before[0]);
    let last = tree(&x).nodes.iter().map(|n| n.id).max().unwrap();
    let r = &mut x.surfaces.access;
    r.disconnect();
    assert!(r.tree().is_none());
    r.connect();
    show(&mut x);
    assert!(tree(&x).nodes.iter().all(|n| n.id > last));
}

#[test]
fn every_place_is_the_drawn_one_at_each_scale() {
    for scale in [1., 1.5, 2.] {
        let (mut x, _h) = named();
        x.open_find();
        show_at(&mut x, scale);
        let is = tree(&x);
        let size = (640. * scale, 320. * scale);
        assert_eq!(is.root().area, Some(((0., 0.), size)));
        let mid = |n: &Node| {
            let ((l, t), (r, b)) = n.area.unwrap();
            assert!(l < r && t < b && r <= size.0 && b <= size.1, "{}", n.name);
            ((l + r) / 2., (t + b) / 2.)
        };
        for n in is.nodes.iter().skip(1) {
            if is.key(n.id).unwrap().0 == Key::Title {
                assert!(n.area.is_none(), "the search field covers it");
                continue;
            }
            let hit = is.hit(mid(n)).unwrap();
            match is.key(n.id).unwrap().0 {
                Key::Control(symbol) => {
                    assert_eq!(hit, n.id);
                    let (px, py) = mid(n);
                    let zone = x.pointer.layout().zone(px, py);
                    assert_eq!(zone, controls::Zone::Symbol(symbol));
                }
                Key::CloseTab(_) => assert_eq!(Some(hit), n.parent),
                // The tabs are as wide as their names: the middle of the row is a tab's or the row's own.
                Key::Tabs => {
                    let over = is.get(hit).unwrap();
                    assert!(
                        over.id == n.id || over.parent == Some(n.id),
                        "{}",
                        over.name
                    );
                }
                _ => assert_eq!(hit, n.id, "{}", n.name),
            }
        }
        // The first cell of the terminal starts where the document does.
        let document = is.document().unwrap();
        let text = document.text.as_ref().unwrap();
        let cell = text.rectangle(0).unwrap();
        assert_eq!(cell.0, document.area.unwrap().0);
        assert_eq!(cell.1.0 - cell.0.0, 8. * scale);
        assert_eq!(text.hit(cell.0), Some(0));
        assert_eq!(is.hit((size.0 - 1., 1.)), Some(is.root().id));
        assert_eq!(is.hit((size.0, 1.)), None);

        // A panel covers what is under it, and its rows are where a click picks them.
        for open in [
            (|x: &mut Ui| x.open_menu()) as fn(&mut Ui),
            |x| x.paste_in_tab(0, "a\nb"),
            |x| x.open_preferences(),
        ] {
            let (mut x, _h) = named();
            open(&mut x);
            show_at(&mut x, scale);
            let is = tree(&x);
            let layout = match &x.widget_pointer.layout {
                Some(layout) => layout,
                None => match x.keyboard.page.shown(KeyLayout::System) {
                    Some(crate::keyboard_page::spoken::Shown::Preferences { layout, .. }) => layout,
                    _ => unreachable!(),
                },
            };
            let mut rows = 0;
            for n in &is.nodes {
                if let Key::Item(..) | Key::Row(..) = is.key(n.id).unwrap().0
                    && n.area.is_some()
                {
                    // An arrow of the row may be there: it is in the row, where a click on it is one.
                    let over = is.get(is.hit(mid(n)).unwrap()).unwrap();
                    assert!(
                        over.id == n.id || over.parent == Some(n.id),
                        "{}",
                        over.name
                    );
                    assert_eq!(menu::hit(layout, mid(n)), Some(layout.first_item + rows));
                    rows += 1;
                }
                if let Key::Arrow(_, id, more) = is.key(n.id).unwrap().0
                    && n.area.is_some()
                {
                    let at = mid(n);
                    let row = menu::hit(layout, at).unwrap();
                    assert_eq!(is.hit(at), Some(n.id));
                    assert_eq!(layout.arrow(row, at), Some(more), "{id}");
                    let ((l, t), (r, b)) = n.area.unwrap();
                    assert!(r - l >= 24. * scale && b - t >= 24. * scale, "{id}");
                }
            }
            assert_eq!(rows, layout.rows.len());
        }
        let mut x = root();
        ask(
            &mut x,
            Role::Field,
            "Command line",
            Action::SetValue("ls".into()),
        );
        show_at(&mut x, scale);
        let line = node(&x, Role::Field, "Command line");
        let is = tree(&x);
        let title = node(&x, Role::Label, "Commands of Xiu");
        let ((l, _), (r, _)) = title.area.expect("the title is drawn");
        assert_eq!(l + r, size.0, "in the middle of the window");
        assert_eq!(is.hit(mid(&title)), Some(title.id));
        let text = is.document().unwrap().text.as_ref().unwrap().clone();
        let caret = text.rectangle(text.content.caret.unwrap()).unwrap();
        let ((l, t), (r, b)) = line.area.unwrap();
        assert!(l <= caret.0.0 && caret.1.0 <= r && t <= caret.0.1 && caret.1.1 <= b);
    }
}

#[test]
fn a_flood_of_output_or_of_nodes_is_bounded() {
    let (mut x, h) = named();
    x.surfaces.access.take_events();
    feed(&h[1], &mut x, &b"flood\r\n".repeat(20_000));
    show(&mut x);
    let events = x.surfaces.access.take_events();
    assert!(events.len() <= MAX_EVENTS);
    assert!(events.contains(&Event::MuchOutput("much output")));
    let words = tree(&x).document().unwrap().text.clone().unwrap();
    assert!(words.content.text.len() < 80 * 24);
    // The text changed, no node did. Now it can scroll, which its actions say.
    assert!(x.surfaces.access.take_changes().is_empty());

    // Many frames that nobody asks about.
    let title = "t".repeat(3000);
    for n in 0..40 {
        x.surfaces.tabs.order[0].set_title(format!("{n}{title}"));
        x.surfaces.message = Some(format!("message {n}"));
        show(&mut x);
        assert!(node_names(&x) <= 1100);
    }
    let changes = x.surfaces.access.take_changes();
    assert_eq!(changes, [Change::Everything]);
    // More tabs than there may be changes, closed in one frame. The focus is told apart.
    for _ in 0..40 {
        x.surfaces.tabs.push("shell://", "Shell");
    }
    show(&mut x);
    x.surfaces.access.take_changes();
    let new = x.surfaces.tabs.order[2..].iter().map(|s| s.id);
    for id in new.collect::<Vec<_>>() {
        x.surfaces.remove_tab(id);
    }
    show(&mut x);
    let changes = x.surfaces.access.take_changes();
    let focus = Change::Focus(tree(&x).focus);
    assert_eq!(changes, [Change::Everything, focus]);
}

fn node_names(x: &Ui) -> usize {
    let tree = tree(x);
    tree.nodes.iter().map(|n| n.name.len()).max().unwrap()
}

#[test]
fn each_change_is_told_once() {
    let (mut x, h) = named();
    let id = |x: &Ui, role, name| node(x, role, name).id;
    let changes = |x: &mut Ui| {
        show(x);
        x.surfaces.access.take_changes()
    };
    assert_eq!(changes(&mut x), []);
    let window = tree(&x).root().id;
    let document = tree(&x).document().unwrap().id;
    x.open_find();
    let told = changes(&mut x);
    let find = id(&x, Role::Field, "Find");
    assert_eq!(told, [Change::Added(find), Change::Focus(Some(find))]);
    press(&mut x, "f", NONE);
    assert_eq!(
        changes(&mut x),
        [Change::Description(find), Change::Value(find)]
    );
    press(&mut x, "Escape", NONE);
    assert_eq!(
        changes(&mut x),
        [Change::Removed(find), Change::Focus(Some(document))]
    );
    x.surfaces.message = Some("Tab unknown".into());
    let told = changes(&mut x);
    let notice = id(&x, Role::Message, "Tab unknown");
    assert_eq!(
        told,
        [
            Change::Added(notice),
            Change::Message(notice, "Tab unknown".into())
        ]
    );
    assert_eq!(changes(&mut x), []);
    x.surfaces.message = Some("Keyboard in use".into());
    assert_eq!(
        changes(&mut x),
        [Change::Message(notice, "Keyboard in use".into())]
    );
    x.surfaces.message = None;
    assert_eq!(changes(&mut x), [Change::Removed(notice)]);
    x.open_menu();
    let told = changes(&mut x);
    let menu = tree(&x)
        .nodes
        .iter()
        .find(|n| n.state.modal)
        .unwrap()
        .clone();
    assert_eq!(menu.parent, Some(window));
    // Its rows come with it, and what is behind is off.
    assert!(told.contains(&Change::Added(menu.id)));
    assert!(
        !told
            .iter()
            .any(|c| menu.children.iter().any(|id| *c == Change::Added(*id)))
    );
    assert!(told.contains(&Change::State(id(&x, Role::Tab, "one"))));
    assert_eq!(told.last(), Some(&Change::Focus(Some(menu.children[0]))));
    press(&mut x, "Escape", NONE);
    changes(&mut x);
    // A frame that was not taken is not lost, and the last focus is the one that counts.
    x.open_find();
    show(&mut x);
    press(&mut x, "Escape", NONE);
    let told_late = changes(&mut x);
    let focus = |c: &&Change| matches!(c, Change::Focus(_));
    assert_eq!(told_late.iter().filter(focus).count(), 1);
    assert_eq!(told_late.last(), Some(&Change::Focus(Some(document))));
    // Another program in a tab is another name for it. A title that its program sets is not: the row does not
    // show it.
    feed(&h[0], &mut x, b"\x1b]2;uno\x07");
    assert_eq!(changes(&mut x), []);
    x.surfaces.tabs.order[0].set_program(Some("uno"));
    show(&mut x);
    let tab = id(&x, Role::Tab, "uno");
    let close = id(&x, Role::Button, "Close uno");
    assert_eq!(changes(&mut x), [Change::Name(tab), Change::Name(close)]);
}

#[test]
fn nothing_of_a_tab_behind_nor_of_an_answer_without_echo_is_told() {
    let (mut x, h) = named();
    feed(&h[0], &mut x, b"\r\nHIDDEN");
    x.ime_event(Ime::Commit("PASSWORD".into()));
    assert_eq!(recv(&h[1].writes), b"PASSWORD");
    x.ime_event(Ime::Preedit("COMPOSED".into(), None));
    feed(&h[1], &mut x, b"\r\n\x1b[8mCONCEALED\x1b[0m");
    let is = text(&mut x);
    for word in ["HIDDEN", "behind", "PASSWORD", "COMPOSED", "CONCEALED"] {
        assert!(!is.contains(word), "{word} in\n{is}");
    }
    x.ime_event(Ime::Preedit(String::new(), None));
    // The tab that was in front goes from the tree before the next frame.
    let link = x.access_link();
    link.connect();
    x.surfaces.access.wake();
    show(&mut x);
    assert!(link.tree().unwrap().as_text().contains("front"));
    x.select_id(1);
    let between = link.tree().unwrap();
    assert!(between.document().is_none() && between.focus.is_none());
    show(&mut x);
    let is = link.tree().unwrap().as_text();
    assert!(is.contains("HIDDEN") && !is.contains("front"), "{is}");
    // Root's page hides the terminal, and then its text is not told.
    x.open_preferences();
    assert!(!text(&mut x).contains("HIDDEN"));
}

#[test]
fn a_provider_reads_and_asks_from_its_own_thread_and_after_the_window() {
    fn anywhere<T: Send + Sync + Clone + 'static>(_: &T) {}
    let (tx, wakes) = std::sync::mpsc::channel();
    let h = Harness::new(Kind::Linux);
    let mut x = empty_ui(WakeSender::new(tx, |tx, e| tx.send(e).is_ok()));
    x.surfaces.attempted = true;
    x.surfaces.front = Front::Tab;
    x.surfaces.tabs.push("shell://", "Shell");
    x.surfaces.attach(h.tab);
    let link: Link = x.access_link();
    anywhere(&link);
    assert_eq!(link.ask(1, Action::Press), Err(Refused::Gone));
    assert!(wakes.try_recv().is_err());
    link.connect();
    link.connect();
    assert_eq!(recv(&wakes), UserEvent::Access);
    assert!(wakes.try_recv().is_err());
    assert!(link.tree().is_none() && !x.surfaces.access.connected());
    assert!(x.surfaces.access.wake().is_empty());
    assert!(x.surfaces.access.connected());
    let menu = Key::Control(controls::Symbol::Menu);
    let draft = |x: &Xiu<_>| {
        let mut d = super::tree::Draft::default();
        let window = d.add(None, Key::Window, Node::new(Role::Window, ""));
        let mut node = Node::new(Role::Button, "Menu");
        node.allows = super::tree::Allows::PRESS | super::tree::Allows::SET_VALUE;
        d.add(Some(window), menu, node);
        assert!(x.surfaces.access.connected());
        d
    };
    let first = draft(&x);
    x.surfaces.access.publish(first, |_| true);
    let there = link.clone();
    let asked = std::thread::spawn(move || {
        let id = there.tree().unwrap().root().children[0];
        assert_eq!(there.ask(id, Action::Select), Err(Refused::NotOffered));
        assert_eq!(there.ask(id + 100, Action::Press), Err(Refused::Gone));
        let long = "x".repeat(super::MAX_VALUE + 1);
        assert_eq!(there.ask(id, Action::SetValue(long)), Err(Refused::TooLong));
        let taken = (0..1000)
            .filter(|_| there.ask(id, Action::Press).is_ok())
            .count();
        assert_eq!(there.ask(id, Action::Press), Err(Refused::Busy));
        taken
    })
    .join()
    .unwrap();
    assert_eq!(asked, super::MAX_ASKED);
    assert_eq!(wakes.try_iter().count(), asked);
    let mut queue = x.surfaces.access.wake();
    assert_eq!(queue.len(), asked);
    let (id, action) = queue.pop_front().unwrap();
    assert_eq!(
        x.access_step(0, id, action),
        Step::Control(controls::Action::Menu)
    );
    link.disconnect();
    assert!(link.tree().is_none());
    x.surfaces.access.wake();
    assert!(!x.surfaces.access.connected());
    link.connect();
    x.surfaces.access.wake();
    let again = draft(&x);
    x.surfaces.access.publish(again, |_| true);
    let kept = link.tree().unwrap();
    drop(x);
    // The tree in hand still reads. The window behind it takes and tells nothing.
    assert_eq!(kept.root().role, Role::Window);
    assert!(link.tree().is_none());
    let button = kept.root().children[0];
    assert_eq!(link.ask(button, Action::Press), Err(Refused::Gone));
    link.connect();
    assert!(link.tree().is_none());
}

/// No window in tests: these are the two places where the window's own loop comes in.
#[test]
fn a_presented_frame_publishes_and_a_wake_is_carried_out() {
    let flat = |s: &str| s.split_whitespace().collect::<String>();
    let window = flat(include_str!("../../window.rs"));
    for part in [
        "read=self.surfaces.access.connected().then(||view.clone());",
        "ifoutcome==FrameOutcome::Presented&&self.surfaces.access.connected()\
         {self.publish_access(read,now);}",
        "self.surfaces.access.blur();",
        // The bars are drawn with the place of the keys, whether the text is or not, and clicked where they were
        // drawn.
        "letlook=self.front();",
        "focus:self.pointer.focus,",
        "self.restore_profiles();self.start_text();",
    ] {
        assert!(window.contains(part), "{part}");
    }
    assert_eq!(window.matches("flash_at,&look,").count(), 2);
    let bars = flat(include_str!("../../tab/widget_input.rs"));
    for part in [
        "tabs:Some(xiu_render::TabBars{",
        "active:self.marked(look.shown),",
        "find:bar.as_deref().filter(|_|look.shown),",
        "title:Some(&look.title),",
        ".or(look.tip),",
        "focus:focus.current(),",
        "pointer.bars=renderer.tab_hits().clone();",
    ] {
        assert!(bars.contains(part), "{part}");
    }
    let commands = flat(include_str!("../../commands.rs"));
    assert!(commands.contains("UserEvent::Access=>xiu.access_event(event_loop),"));
    // Out of the taskbar, else it stays there.
    let act = flat(include_str!("act.rs"));
    assert!(act.contains("window.set_minimized(false);window.focus_window();"));
}

#[test]
fn without_a_reader_nothing_is_built_or_kept() {
    let (mut x, h) = named();
    x.surfaces.access.disconnect();
    let counts = |x: &Ui| (x.surfaces.access.builds(), x.surfaces.access.trees());
    let before = counts(&x);
    let open: [fn(&mut Ui); 5] = [
        |x| x.open_menu(),
        |x| x.surfaces.menu = None,
        |x| x.open_find(),
        |x| x.open_preferences(),
        |x| x.select_id(ROOT),
    ];
    for open in open {
        open(&mut x);
        feed(&h[1], &mut x, b"more\r\n");
        show(&mut x);
        let access = &mut x.surfaces.access;
        assert!(access.tree().is_none() && access.snapshot().is_none());
        assert!(access.take_changes().is_empty() && access.take_events().is_empty());
        assert!(access.reader.is_none() && access.link.is_none());
    }
    assert_eq!(counts(&x), before);
    x.surfaces.access.connect();
    show(&mut x);
    show(&mut x);
    assert_eq!(x.surfaces.access.trees(), before.1 + 2);
}
