//! Every row of every menu, by keys and by the pointer, at each size of text and of window, and
//! what the pointer does on pop-ups that lie on each other.
use super::*;
use crate::tab::tests::Harness;
use crate::window::tests::ui;
use crate::window::widget_input::REST_MS;
use winit::dpi::PhysicalPosition;
use winit::event::{DeviceId, ElementState, MouseButton};
use xiu_core::grid::CellSize;
use xiu_core::menu::{Layout, MenuKey, MenuOutcome, Rect, Spot, preferences::Preferences};
use xiu_core::text::str_width;
use xiu_pty::lifecycle::Kind;
use xiu_render::menu_layout;

#[path = "raise_tests.rs"]
mod raise_tests;

type Ui = Xiu<()>;

const SCALES: [f64; 3] = [1., 1.5, 2.];
/// Columns and rows: the usual window, a small one and a wide one.
const WINDOWS: [(u32, u32); 3] = [(80, 24), (26, 8), (240, 60)];

fn cell(scale: f64) -> CellSize {
    CellSize {
        width: (9. * scale).round() as u32,
        height: (18. * scale).round() as u32,
    }
}

fn pixels((columns, rows): (u32, u32), cell: CellSize) -> (u32, u32) {
    (columns * cell.width, rows * cell.height + 2 * cell.height)
}

fn inside(outer: Rect, inner: Rect) -> bool {
    inner.x >= outer.x
        && inner.y >= outer.y
        && inner.x + inner.width <= outer.x + outer.width
        && inner.y + inner.height <= outer.y + outer.height
}

fn letters(text: &str) -> String {
    text.chars().filter(|c| *c != ' ').collect()
}

/// The words as drawn are the words in full, or they end in the mark that says they do not.
fn whole_or_marked(drawn: &[String], full: &str) -> bool {
    let all = letters(&drawn.concat());
    all == letters(full)
        || drawn.last().is_some_and(|last| last.ends_with('…'))
            && letters(full).starts_with(all.trim_end_matches('…'))
}

/// No pop-up of the chain leaves the window, and no text is cut but with the mark.
fn check(menu: &Menu, top: &Layout, viewport: (u32, u32), cell: CellSize, what: &str) {
    let window = Rect {
        x: 0,
        y: 0,
        width: viewport.0,
        height: viewport.1,
    };
    let menus = std::iter::successors(Some(menu), |m| m.parent());
    assert_eq!(top.chain().count(), menu.depth() + 1, "{what}");
    for (menu, place) in menus.zip(top.chain()) {
        assert!(inside(window, place.panel), "{what}: {:?}", place.panel);
        assert!(!place.rows.is_empty(), "{what}: no row is drawn");
        for (line, rect) in place.title_text.iter().zip(&place.title) {
            assert!(inside(place.panel, *rect), "{what}: title {line:?}");
            assert!(
                str_width(line) as u32 * cell.width <= rect.width,
                "{what}: {line:?} is wider than its line"
            );
        }
        if menu.scrolls() {
            for line in &place.title_text {
                assert!(
                    menu.title_lines.contains(line) || line.ends_with('…'),
                    "{what}: {line:?}"
                );
            }
        } else if !place.title_text.is_empty() {
            assert!(
                whole_or_marked(&place.title_text, &menu.title_lines.concat()),
                "{what}: title {:?}",
                place.title_text
            );
        }
        let inset = cell.width.min(place.panel.width / 8);
        for (i, (rect, lines)) in place.rows.iter().zip(&place.row_text).enumerate() {
            let item = &menu.items[place.first_item + i];
            assert!(inside(place.panel, *rect), "{what}: row {}", item.id);
            let arrow = if item.children.is_empty() {
                0
            } else {
                menu::ARROW_COLUMNS as u32 * cell.width
            };
            let room = rect.width.saturating_sub(2 * inset + arrow);
            for line in lines {
                assert!(
                    str_width(line) as u32 * cell.width <= room,
                    "{what}: {line:?} is wider than its row"
                );
            }
            assert!(
                lines.len() as u32 * cell.height <= rect.height,
                "{what}: {lines:?} is higher than its row"
            );
            if let Some(pair) = place.arrows(place.first_item + i) {
                // The name, the value and what follows each end in the mark where they are cut,
                // and both arrows are there.
                let drawn: Vec<char> = lines[0].chars().collect();
                let [less, more] =
                    pair.map(|a| ((a.glyph.x - rect.x - inset) / cell.width) as usize);
                let part = |range: &[char]| [range.iter().collect::<String>().trim().to_owned()];
                let label = item.row_label();
                let (_, after) = label.rsplit_once('›').unwrap();
                let value = item.spoken.value.as_deref().unwrap();
                assert!(whole_or_marked(&part(&drawn[..less]), item.name()));
                assert!(whole_or_marked(&part(&drawn[less + 1..more]), value));
                let rest = part(&drawn[more + 1..]);
                assert!(rest[0].is_empty() || whole_or_marked(&rest, after));
                for arrow in pair {
                    assert!(inside(*rect, arrow.glyph) && inside(*rect, arrow.target));
                }
                continue;
            }
            assert!(
                whole_or_marked(lines, &item.row_label()),
                "{what}: {lines:?} of {:?}",
                item.row_label()
            );
        }
    }
}

/// The menu after the rows of `path` were opened one after the other.
fn opened(make: &dyn Fn() -> Menu, path: &[usize]) -> Menu {
    let mut menu = make();
    for &row in path {
        assert_eq!(menu::activate(&mut menu, row), MenuOutcome::Stay);
    }
    assert_eq!(menu.depth(), path.len());
    menu
}

/// Every row of the menu at `path` and of the submenus under it: reached by the arrows and by
/// the pointer, with the same result, which is what the row says. Returns the rows it did.
fn walk(
    make: &dyn Fn() -> Menu,
    path: &mut Vec<usize>,
    viewport: (u32, u32),
    scale: f64,
    what: &str,
    window: &mut Ui,
) -> usize {
    let cell = cell(scale);
    let place = |menu: &Menu| menu_layout(menu, viewport, cell, scale);
    let here = opened(make, path);
    check(&here, &place(&here), viewport, cell, what);
    let mut done = 0;
    for row in 0..here.items.len() {
        let item = here.items[row].clone();
        let what = format!("{what}, {} ({path:?})", item.id);
        if item.enabled.is_err() {
            // A row that is off is never under the keys, and a press on it does nothing.
            let mut menu = opened(make, path);
            assert_eq!(menu::activate(&mut menu, row), MenuOutcome::Stay, "{what}");
            assert_eq!(menu.depth(), path.len(), "{what}");
            continue;
        }
        // By the keys: from the first row down to this one, then Enter.
        let mut keyed = opened(make, path);
        let layout = place(&keyed);
        menu::key_in(&mut keyed, MenuKey::Home, Some(&layout));
        for _ in 0..here.items.len() {
            if keyed.focus == row {
                break;
            }
            let layout = place(&keyed);
            check(&keyed, &layout, viewport, cell, &what);
            assert_eq!(
                menu::key_in(&mut keyed, MenuKey::Down, Some(&layout)),
                MenuOutcome::Stay
            );
        }
        assert_eq!(keyed.focus, row, "{what}: the arrows do not reach it");
        let layout = place(&keyed);
        assert_eq!(layout.row(row), Some(layout.focus), "{what}");
        let by_keys = menu::key_in(&mut keyed, MenuKey::Enter, Some(&layout));
        // By the pointer: the wheel until the row is drawn, then a press in its middle.
        let mut pointed = opened(make, path);
        let mut layout = place(&pointed);
        for _ in 0..here.items.len() {
            if layout.row(row).is_some() {
                break;
            }
            pointed.scroll(if row < layout.first_item { -1 } else { 1 });
            layout = place(&pointed);
        }
        let rect = layout
            .row(row)
            .unwrap_or_else(|| panic!("{what}: the wheel does not bring it"));
        let middle = (
            f64::from(rect.x) + f64::from(rect.width) / 2.,
            f64::from(rect.y) + f64::from(rect.height) / 2.,
        );
        assert_eq!(
            menu::spot(&layout, middle),
            Some(Spot::Row(0, row)),
            "{what}"
        );
        // The press and the release as the window gets them, on the frame as it was shown.
        window.surfaces.menu = Some(pointed);
        window
            .widget_pointer
            .presented(&window.surfaces, Some(layout));
        let [down, up] = click(window, middle);
        assert_eq!(down, Some(MenuOutcome::Stay), "{what}");
        let by_pointer = up.unwrap_or_else(|| panic!("{what}: the release is not the menu's"));
        let pointed = window.surfaces.menu.take().unwrap();
        assert_eq!(by_keys, by_pointer, "{what}");
        assert_eq!(keyed, pointed, "{what}");
        done += 1;
        if item.children.is_empty() {
            assert_eq!(by_keys, MenuOutcome::Activate(item.action), "{what}");
            continue;
        }
        // A submenu: a pop-up of its own with the row's rows, on top of this one, which stays.
        assert_eq!(by_keys, MenuOutcome::Stay, "{what}");
        assert_eq!(keyed.depth(), path.len() + 1, "{what}");
        let ids = |rows: &[menu::MenuItem]| rows.iter().map(|i| i.id).collect::<Vec<_>>();
        assert_eq!(ids(&keyed.items), ids(&item.children), "{what}");
        let layout = place(&keyed);
        let parent = layout.parent.as_deref().expect("the parent stays drawn");
        assert_eq!(parent.row(row), Some(parent.focus), "{what}");
        // Left and Esc go one step back, to the row that led here.
        for back in [MenuKey::Left, MenuKey::Escape] {
            let mut menu = keyed.clone();
            assert_eq!(menu::key_in(&mut menu, back, None), MenuOutcome::Stay);
            assert_eq!((menu.depth(), menu.focus), (path.len(), row), "{what}");
        }
        path.push(row);
        done += walk(make, path, viewport, scale, &what, window);
        path.pop();
    }
    done
}

#[test]
fn every_row_of_every_menu_is_reached_by_keys_and_by_the_pointer_at_each_size() {
    let x = ui(Harness::new(Kind::Linux).tab);
    let mut window = ui(Harness::new(Kind::Linux).tab);
    let shell = x.shell.as_ref().unwrap();
    let link = Some(xiu_term::ViewerAction::Open("https://example.org/".into()));
    type Make<'a> = Box<dyn Fn() -> Menu + 'a>;
    /// The rows that can be chosen, with those of the submenus.
    fn rows(items: &[menu::MenuItem]) -> usize {
        let on = items.iter().filter(|i| i.enabled.is_ok());
        on.map(|i| 1 + rows(&i.children)).sum()
    }
    let menus: [(&str, usize, Make); 6] = [
        ("the window's menu", 7, Box::new(|| x.window_menu())),
        ("the menu of a right click", 15, {
            let link = link.clone();
            let x = &x;
            Box::new(move || {
                let window = x.window_menu();
                let mut menu = terminal_menu(true, true, link.clone(), false, false, window);
                menu.at = Some((400, 300));
                menu
            })
        }),
        (
            "the menu of a right click on an ended tab",
            4,
            Box::new(|| {
                let mut menu = terminal_menu(false, false, None, true, false, x.window_menu());
                menu.at = Some((30, 4000));
                menu
            }),
        ),
        ("Help", 1, Box::new(crate::keyboard::help_menu)),
        (
            "Help from the menu",
            1,
            Box::new(|| {
                let mut menu = x.window_menu();
                let help = menu.items.iter().position(|i| i.id == "xiu.help").unwrap();
                menu::activate(&mut menu, help);
                menu.open_child(crate::keyboard::help_menu());
                menu
            }),
        ),
        (
            "Sessions & Preferences",
            15,
            Box::new(|| Preferences::new(shell).menu),
        ),
    ];
    for scale in SCALES {
        for grid in WINDOWS {
            let viewport = pixels(grid, cell(scale));
            window.pointer.set_size(viewport);
            for (name, least, make) in &menus {
                let what = format!("{name} at {scale} in {grid:?}");
                let base = make().depth();
                let walked = if base == 0 {
                    let path = &mut Vec::new();
                    walk(make.as_ref(), path, viewport, scale, &what, &mut window)
                } else {
                    // Opened from a menu already: its own rows, on that menu.
                    let menu = make();
                    let layout = menu_layout(&menu, viewport, cell(scale), scale);
                    check(&menu, &layout, viewport, cell(scale), &what);
                    let mut keyed = menu.clone();
                    let answer = menu::key_in(&mut keyed, MenuKey::Enter, Some(&layout));
                    assert_eq!((answer, keyed.depth()), (MenuOutcome::Stay, 0), "{what}");
                    menu.items.len()
                };
                assert_eq!(walked, rows(&make().items), "{what}: every row was done");
                assert!(walked >= *least, "{what}: {walked} rows");
            }
        }
    }
}

fn moved(at: (f64, f64)) -> WindowEvent {
    WindowEvent::CursorMoved {
        device_id: DeviceId::dummy(),
        position: PhysicalPosition::new(at.0, at.1),
    }
}

fn button(state: ElementState) -> WindowEvent {
    WindowEvent::MouseInput {
        device_id: DeviceId::dummy(),
        state,
        button: MouseButton::Left,
    }
}

const VIEWPORT: (u32, u32) = (720, 480);

/// A frame was presented: the pop-ups are where the pointer finds them.
fn present(x: &mut Ui) -> Layout {
    present_in(x, VIEWPORT)
}

fn present_in(x: &mut Ui, viewport: (u32, u32)) -> Layout {
    let layout = menu_layout(x.surfaces.widget().unwrap(), viewport, cell(1.), 1.);
    x.widget_pointer
        .presented(&x.surfaces, Some(layout.clone()));
    layout
}

fn send(x: &mut Ui, event: &WindowEvent) -> Option<MenuOutcome> {
    x.widget_pointer
        .event(&mut x.surfaces, x.pointer.layout(), event)
}

/// The pointer goes to `at` at `now`. Whether the menu changed by that.
fn point(x: &mut Ui, at: (f64, f64), now: u64) -> bool {
    assert_eq!(send(x, &moved(at)), None);
    x.widget_pointer.hover(&mut x.surfaces, now)
}

fn click(x: &mut Ui, at: (f64, f64)) -> [Option<MenuOutcome>; 2] {
    send(x, &moved(at));
    [ElementState::Pressed, ElementState::Released].map(|state| send(x, &button(state)))
}

fn at(rect: Rect) -> (f64, f64) {
    (f64::from(rect.x) + 3., f64::from(rect.y) + 3.)
}

fn depth(x: &Ui) -> Option<usize> {
    x.surfaces.widget().map(Menu::depth)
}

/// The window's menu with View's submenu open, as drawn.
fn with_submenu() -> (Ui, Layout) {
    let mut x = ui(Harness::new(Kind::Linux).tab);
    x.pointer.set_size(VIEWPORT);
    x.open_menu();
    assert_eq!(
        menu::activate(x.surfaces.widget_mut().unwrap(), 1),
        MenuOutcome::Stay
    );
    let layout = present(&mut x);
    (x, layout)
}

#[test]
fn a_click_on_a_row_of_a_parent_goes_back_to_it_and_does_what_the_row_says() {
    let (mut x, layout) = with_submenu();
    let parent = layout.parent.as_deref().unwrap();
    // The submenu lies beside its row and on its parent's edge: both are there to be hit.
    assert_eq!(
        menu::spot(&layout, at(layout.rows[0])),
        Some(Spot::Row(0, 0))
    );
    assert_eq!(
        menu::spot(&layout, at(parent.rows[5])),
        Some(Spot::Row(1, 5))
    );
    let lap = (
        f64::from(layout.panel.x) + 1.,
        f64::from(layout.panel.y) + 1.,
    );
    assert!(parent.panel.contains(lap));
    assert_eq!(menu::spot(&layout, lap), Some(Spot::Panel(0)));
    // The row that leads on: the deeper pop-ups go, its own submenu is open again.
    assert_eq!(
        click(&mut x, at(parent.focus)),
        [Some(MenuOutcome::Stay); 2]
    );
    assert_eq!(depth(&x), Some(1));
    // Another row of the parent: the submenu is gone and the row is done.
    let layout = present(&mut x);
    let parent = layout.parent.as_deref().unwrap();
    assert_eq!(
        click(&mut x, at(parent.rows[5])),
        [
            Some(MenuOutcome::Stay),
            Some(MenuOutcome::Activate(menu::Action::CloseWindow))
        ]
    );
    assert_eq!(depth(&x), Some(0));
    assert_eq!(x.surfaces.widget().unwrap().focus, 5);
}

#[test]
fn a_click_beside_all_pop_ups_closes_them_all_and_is_taken_from_the_program() {
    let (mut x, layout) = with_submenu();
    let parent = layout.parent.as_deref().unwrap();
    // Between the rows and the edge of a pop-up: taken, and nothing closes.
    let edge = (
        f64::from(parent.panel.x) + 2.,
        f64::from(parent.panel.y) + 1.,
    );
    assert_eq!(menu::spot(&layout, edge), Some(Spot::Panel(1)));
    assert_eq!(click(&mut x, edge), [Some(MenuOutcome::Stay); 2]);
    assert_eq!(depth(&x), Some(1));
    // On the text: both edges are the menu's (`Some`), so that neither reaches the tab.
    let text = (600., 400.);
    assert_eq!(menu::spot(&layout, text), None);
    let [down, up] = click(&mut x, text);
    assert_eq!(
        (down, up),
        (Some(MenuOutcome::Stay), Some(MenuOutcome::Back))
    );
    x.answer_widget(0, up.unwrap());
    assert_eq!(depth(&x), None);
}

#[test]
fn resting_on_a_row_opens_its_submenu_and_crossing_rows_closes_none() {
    let mut x = ui(Harness::new(Kind::Linux).tab);
    x.pointer.set_size(VIEWPORT);
    x.open_menu();
    let layout = present(&mut x);
    // On the row with the arrow: it has the focus at once, its submenu after the rest.
    assert!(point(&mut x, at(layout.rows[1]), 1000));
    assert_eq!(x.surfaces.widget().unwrap().focus, 1);
    assert_eq!(x.widget_pointer.rest_deadline(), Some(1000 + REST_MS));
    assert!(!x.widget_pointer.tick(&mut x.surfaces, 1000 + REST_MS - 1));
    assert_eq!(depth(&x), Some(0));
    // A key pressed meanwhile has the last word: nothing opens under it.
    let menu = x.surfaces.widget_mut().unwrap();
    menu::key_in(menu, MenuKey::Down, None);
    assert!(!x.widget_pointer.tick(&mut x.surfaces, 1000 + REST_MS));
    assert_eq!(
        (depth(&x), x.surfaces.widget().unwrap().focus),
        (Some(0), 2)
    );
    assert!(point(&mut x, at(layout.rows[1]), 1500));
    assert!(x.widget_pointer.tick(&mut x.surfaces, 1500 + REST_MS));
    assert_eq!(depth(&x), Some(1));
    assert_eq!(x.widget_pointer.rest_deadline(), None);
    // On the way into the submenu the pointer crosses the parent's next row, and is gone
    // from it before the rest is over: the submenu stays.
    let layout = present(&mut x);
    let parent = layout.parent.as_deref().unwrap();
    point(&mut x, at(parent.rows[2]), 2000);
    assert_eq!(x.widget_pointer.rest_deadline(), Some(2000 + REST_MS));
    point(&mut x, at(layout.rows[0]), 2100);
    assert_eq!(x.widget_pointer.rest_deadline(), None);
    assert!(!x.widget_pointer.tick(&mut x.surfaces, 2000 + REST_MS));
    assert_eq!(depth(&x), Some(1));
    // The row that leads on asks for nothing.
    point(&mut x, at(parent.focus), 2200);
    assert_eq!(x.widget_pointer.rest_deadline(), None);
    // Resting on another row of the parent: back to it, on that row, which is not done.
    point(&mut x, at(parent.rows[2]), 3000);
    assert!(x.widget_pointer.tick(&mut x.surfaces, 3000 + REST_MS));
    let menu = x.surfaces.widget().unwrap();
    assert_eq!((menu.depth(), menu.items[menu.focus].id), (0, "xiu.help"));
}

#[test]
fn a_question_is_not_answered_by_a_pointer_or_a_wheel_that_passes_over_it() {
    use xiu_core::question;
    let mut x = ui(Harness::new(Kind::Linux).tab);
    x.pointer.set_size(VIEWPORT);
    let unmoved = |x: &mut Ui, what: &str| {
        let layout = present(x);
        let before = x.surfaces.widget().unwrap().focus;
        let other = layout.rows[1 - before];
        assert!(!point(x, at(other), 4000), "{what}");
        assert_eq!(x.widget_pointer.rest_deadline(), None, "{what}");
        for rows in [1., -1., 3.] {
            assert!(!x.widget_pointer.wheel(&mut x.surfaces, rows), "{what}");
        }
        assert_eq!(x.surfaces.widget().unwrap().focus, before, "{what}");
        // A press on the row answers, as it did.
        let [_, up] = click(x, at(other));
        assert!(matches!(up, Some(MenuOutcome::Activate(_))), "{what}");
    };
    // One that the window asks where a menu lies, such as before a profile starts something.
    let ask = question::close(
        "job",
        &[menu::Action::CloseNow, menu::Action::Cancel],
        menu::Action::Cancel,
    );
    assert_ne!(ask.identity, menu::Identity::Menu);
    x.surfaces.menu = Some(ask);
    assert_eq!(x.surfaces.owner(), Some(widget_input::Owner::Menu));
    unmoved(&mut x, "a question of the window");
    // One of the tab, such as before a paste of several lines.
    x.surfaces.menu = None;
    x.paste_in_tab(0, "one\ntwo");
    assert_eq!(x.surfaces.owner(), Some(widget_input::Owner::Tab));
    unmoved(&mut x, "a question of the tab");
}

#[test]
fn rows_that_do_not_all_fit_stay_under_the_pointer_and_parts_of_a_notch_add_up() {
    let mut x = ui(Harness::new(Kind::Linux).tab);
    let low = (720, 110);
    x.pointer.set_size(low);
    x.terminal_menu(0, (48., 20.), None);
    let layout = present_in(&mut x, low);
    let rows = x.surfaces.widget().unwrap().items.len();
    assert!(layout.rows.len() < rows && layout.rows.len() >= 2);
    // The pointer over a drawn row: the focus stays, or the rows would move under it.
    let before = x.surfaces.widget().unwrap().focus;
    let aimed = layout.first_item + 1;
    assert_ne!(aimed, before);
    assert!(!point(&mut x, at(layout.rows[1]), 10));
    assert_eq!(x.surfaces.widget().unwrap().focus, before);
    assert_eq!(present_in(&mut x, low), layout);
    // The wheel moves them, a whole row for a whole notch, parts of one kept.
    send(&mut x, &moved(at(layout.rows[0])));
    assert!(!x.widget_pointer.wheel(&mut x.surfaces, 0.4));
    assert!(!x.widget_pointer.wheel(&mut x.surfaces, 0.4));
    assert_eq!(x.surfaces.widget().unwrap().focus, before);
    assert!(x.widget_pointer.wheel(&mut x.surfaces, 0.4));
    assert!(x.surfaces.widget().unwrap().focus > before);
    // And a press does the row under it.
    let layout = present_in(&mut x, low);
    let id = x.surfaces.widget().unwrap().items[layout.first_item + 1].id;
    let [_, up] = click(&mut x, at(layout.rows[1]));
    let menu = x.surfaces.widget().unwrap();
    assert_eq!(menu.items[menu.focus].id, id);
    assert!(matches!(up, Some(MenuOutcome::Activate(_))));
}

#[test]
fn the_wheel_moves_only_the_topmost_pop_up_under_the_pointer_and_its_cross_is_esc() {
    let mut x = ui(Harness::new(Kind::Linux).tab);
    x.pointer.set_size(VIEWPORT);
    x.open_menu();
    let chosen = menu::activate(x.surfaces.widget_mut().unwrap(), 2);
    assert_eq!(x.window_choice(chosen), Some(menu::Action::Help));
    assert_eq!(depth(&x), Some(1));
    // A window so wide that Help in its middle leaves the menu free, and so low that Help
    // has more lines than it shows.
    let wide = (1600, 300);
    let present = |x: &mut Ui| present_in(x, wide);
    x.pointer.set_size(wide);
    let layout = present(&mut x);
    let parent = layout.parent.as_deref().unwrap();
    let first = layout.title_text[1].clone();
    // On the text and on the menu below Help: nothing moves, whatever the wheel says.
    let on_parent = (
        f64::from(parent.panel.x) + 2.,
        f64::from(parent.panel.y) + 2.,
    );
    assert_eq!(menu::spot(&layout, on_parent), Some(Spot::Panel(1)));
    for beside in [(1500., 290.), on_parent] {
        send(&mut x, &moved(beside));
        assert!(!x.widget_pointer.wheel(&mut x.surfaces, 2.));
        assert_eq!(present(&mut x).title_text[1], first);
    }
    // The menu under Help waits: a pointer resting on one of its rows closes nothing.
    assert_eq!(
        menu::spot(&layout, at(parent.rows[0])),
        Some(Spot::Row(1, 0))
    );
    assert!(!point(&mut x, at(parent.rows[0]), 100));
    assert_eq!(x.widget_pointer.rest_deadline(), None);
    assert!(!x.widget_pointer.tick(&mut x.surfaces, 100 + REST_MS));
    assert_eq!(depth(&x), Some(1));
    // On Help: its lines move.
    send(&mut x, &moved(at(layout.title[1])));
    assert!(x.widget_pointer.wheel(&mut x.surfaces, 2.));
    let layout = present(&mut x);
    assert_ne!(layout.title_text[1], first);
    assert!(x.widget_pointer.wheel(&mut x.surfaces, -2.));
    assert_eq!(present(&mut x).title_text[1], first);
    // The cross: one step back, to the menu and its row Help.
    let cross = layout.close.expect("Help has a cross");
    assert_eq!(menu::spot(&layout, at(cross)), Some(Spot::Cross));
    assert_eq!(click(&mut x, at(cross)), [Some(MenuOutcome::Stay); 2]);
    let menu = x.surfaces.widget().unwrap();
    assert_eq!((menu.depth(), menu.items[menu.focus].id), (0, "xiu.help"));
}

#[test]
fn the_settings_float_on_the_text_and_their_cross_closes_them() {
    let mut x = ui(Harness::new(Kind::Linux).tab);
    x.pointer.set_size(VIEWPORT);
    // The pointer is in the middle of the window, where the panel will lie.
    x.widget_pointer.point = Some((360., 240.));
    x.open_preferences();
    let page = &mut x.keyboard.page;
    // The panel lies on the text: the page gives no text of its own to draw in its place.
    assert!(page.in_preferences() && page.floats() && !page.covers());
    assert!(
        page.view((80, 24), xiu_term::layout::Layout::System, None)
            .is_none()
    );
    let shell = x.shell.as_mut().unwrap();
    let mut drawn = None;
    page.draw_preferences(shell, 80, |menu| {
        let layout = menu_layout(menu, VIEWPORT, cell(1.), 1.);
        drawn = Some(layout.clone());
        (FrameOutcome::Presented, layout)
    });
    let layout = drawn.unwrap();
    let cross = layout.close.expect("the settings have a cross");
    let margins = xiu_core::grid::Margins::even(0);
    // The wheel beside the panel moves nothing in it.
    let wheel = WindowEvent::MouseWheel {
        device_id: DeviceId::dummy(),
        delta: winit::event::MouseScrollDelta::LineDelta(0., -1.),
        phase: winit::event::TouchPhase::Moved,
    };
    let focus = |page: &crate::keyboard_page::KeyboardPage| match page
        .shown(xiu_term::layout::Layout::System)
    {
        Some(crate::keyboard_page::spoken::Shown::Preferences { menu, .. }) => menu.focus,
        _ => panic!("the settings are open"),
    };
    // The wheel at once, before the pointer moves: the panel opened under it.
    assert!(layout.panel.contains((360., 240.)));
    page.pointer(&wheel, cell(1.), margins);
    assert_eq!(focus(page), 3);
    page.pointer(&moved((2., 470.)), cell(1.), margins);
    page.pointer(&wheel, cell(1.), margins);
    assert_eq!(focus(page), 3);
    page.pointer(&moved(at(layout.rows[4])), cell(1.), margins);
    page.pointer(&wheel, cell(1.), margins);
    assert_eq!(focus(page), 6);
    // The cross.
    page.pointer(&moved(at(cross)), cell(1.), margins);
    page.pointer(&button(ElementState::Pressed), cell(1.), margins);
    page.pointer(&button(ElementState::Released), cell(1.), margins);
    page.click(shell);
    assert!(!page.in_preferences());
    // Root's Menu page is text in the terminal, in place of the text.
    page.toggle_menu();
    assert!(page.covers() && !page.floats());
}

// Panels on the text: the settings on the menu they were opened from, the chart of the keyboard
// on the settings, and the one step back from each.

use xiu_core::grid::Margins;
use xiu_core::scene::{Camera, Grid, Pose};
use xiu_term::layout::Layout as Keys;

/// The page that lies on the text, drawn as the window draws it: on the menu it was opened from.
fn float_in(x: &mut Ui, viewport: (u32, u32)) -> (Menu, Layout) {
    let keys = (x.keyboard.layout(0), None);
    let shell = x.shell.as_ref().unwrap();
    let under = x.surfaces.preferences_parent.as_ref();
    let window = (viewport, cell(1.), 1.);
    let mut drawn = None;
    x.keyboard
        .page
        .draw_floating(shell, under, keys, window, |stack, layout| {
            drawn = Some((stack.clone(), layout.clone()));
            FrameOutcome::Presented
        });
    x.keyboard.page.frame_done(FrameOutcome::Presented);
    drawn.expect("a page lies on the text")
}

fn float(x: &mut Ui) -> (Menu, Layout) {
    float_in(x, VIEWPORT)
}

/// An event of the pointer, on the way it takes through the window.
fn pointed(x: &mut Ui, viewport: (u32, u32), event: &WindowEvent) {
    let cell = cell(1.);
    let grid = Grid {
        margins: Margins::even(0),
        cell,
        rows: (viewport.1 / cell.height) as _,
        cols: (viewport.0 / cell.width) as _,
    };
    let shown = (Camera::new(viewport, Pose::FLAT).unwrap(), grid);
    x.pointer_event(event, 0., Some(shown));
    x.sync_surfaces();
}

/// A press and its release at one place.
fn tap(x: &mut Ui, at: (f64, f64)) {
    for event in [
        moved(at),
        button(ElementState::Pressed),
        button(ElementState::Released),
    ] {
        pointed(x, VIEWPORT, &event);
    }
}

/// A key on the way it takes to the open page.
fn key(x: &mut Ui, name: &str) {
    let key = crate::window::tests::stroke(name, name);
    x.keyboard.route(x.shell.as_mut().unwrap(), &key, 0);
    x.sync_surfaces();
}

/// A place in the window's text that no pop-up covers.
fn beside(x: &Ui, layout: &Layout, viewport: (u32, u32)) -> (f64, f64) {
    let free = |p: &(f64, f64)| {
        menu::spot(layout, *p).is_none()
            && x.pointer.layout().zone(p.0, p.1) == xiu_core::controls::Zone::Content
    };
    (0..viewport.1)
        .step_by(10)
        .flat_map(|y| (0..viewport.0).step_by(10).map(move |x| (x, y)))
        .map(|(x, y)| (f64::from(x) + 5., f64::from(y) + 5.))
        .find(free)
        .expect("room beside the pop-ups")
}

/// The settings, opened from their row in the open menu of the window.
fn open_settings(x: &mut Ui) {
    let open = x.surfaces.widget_mut().expect("the menu is open");
    let row = open
        .items
        .iter()
        .position(|i| i.action == menu::Action::Preferences)
        .unwrap();
    let choice = menu::activate(open, row);
    x.answer_widget(0, choice);
    assert!(x.keyboard.page.in_preferences());
}

fn settings_on_the_menu() -> Ui {
    let mut x = ui(Harness::new(Kind::Linux).tab);
    x.pointer.set_size(VIEWPORT);
    x.open_menu();
    open_settings(&mut x);
    x
}

/// The chart of the keyboard, opened from its row in the settings.
fn open_chart(x: &mut Ui) {
    key(x, "End");
    for _ in 0..8 {
        let settings = float(x).0;
        if settings.items[settings.focus].id == "profile.keyboard" {
            break;
        }
        key(x, "ArrowUp");
    }
    key(x, "Enter");
    assert!(x.keyboard.page.scanning() && x.keyboard.page.floats());
}

/// The menu is there again, on the row that led to the settings, with nothing on it.
fn back_on_the_menu(x: &Ui) -> bool {
    let on_its_row = x
        .surfaces
        .widget()
        .is_some_and(|m| m.depth() == 0 && m.items[m.focus].action == menu::Action::Preferences);
    on_its_row && !x.keyboard.page.active() && x.surfaces.preferences_parent.is_none()
}

fn window(viewport: (u32, u32)) -> Rect {
    Rect {
        x: 0,
        y: 0,
        width: viewport.0,
        height: viewport.1,
    }
}

fn overlap(a: Rect, b: Rect) -> bool {
    a.x < b.x + b.width && b.x < a.x + a.width && a.y < b.y + b.height && b.y < a.y + a.height
}

#[test]
fn the_settings_lie_on_the_menu_they_were_opened_from_and_one_step_back_is_that_menu() {
    let mut x = settings_on_the_menu();
    let opened_from = x
        .surfaces
        .preferences_parent
        .clone()
        .expect("the menu is kept");
    let alone = menu_layout(&opened_from, VIEWPORT, cell(1.), 1.);
    let (stack, layout) = float(&mut x);
    // The menu stays drawn under the settings, at its place, on its row that led here.
    assert_eq!(stack.depth(), 1);
    let under = layout.parent.as_deref().expect("the menu is drawn");
    assert_eq!((under.panel, &under.rows), (alone.panel, &alone.rows));
    let leading = stack.parent().unwrap();
    assert_eq!(
        leading.items[leading.focus].action,
        menu::Action::Preferences
    );
    assert!(inside(window(VIEWPORT), layout.panel));
    // Esc: one step back.
    key(&mut x, "Escape");
    assert!(back_on_the_menu(&x));
    // The cross: the same step.
    open_settings(&mut x);
    let (_, layout) = float(&mut x);
    tap(&mut x, at(layout.close.expect("the settings have a cross")));
    assert!(back_on_the_menu(&x));
    // A click on the menu where the settings leave it to be seen: the same step.
    open_settings(&mut x);
    let (_, layout) = float(&mut x);
    let mut on_the_menu = layout
        .parent
        .as_deref()
        .unwrap()
        .rows
        .iter()
        .map(|r| at(*r));
    let on_the_menu = on_the_menu
        .rfind(|p| matches!(menu::spot(&layout, *p), Some(Spot::Row(1, _))))
        .expect("a row of the menu shows beside the settings");
    tap(&mut x, on_the_menu);
    assert!(back_on_the_menu(&x));
    // And from the menu the step back is the text.
    let esc = crate::window::tests::stroke("Escape", "Escape");
    let outcome = x.surfaces.widget_key(&esc, 0, None);
    x.answer_widget(0, outcome);
    assert_eq!(x.surfaces.owner(), None);
    assert!(!x.keyboard.page.active());
}

#[test]
fn a_click_beside_the_panels_and_the_menu_under_them_closes_them_all() {
    for chart in [false, true] {
        let mut x = settings_on_the_menu();
        if chart {
            open_chart(&mut x);
        }
        let (stack, layout) = float(&mut x);
        assert_eq!(stack.depth(), 1 + usize::from(chart));
        let free = beside(&x, &layout, VIEWPORT);
        tap(&mut x, free);
        assert!(!x.keyboard.page.active(), "chart: {chart}");
        assert!(x.surfaces.widget().is_none(), "chart: {chart}");
        assert!(x.surfaces.preferences_parent.is_none(), "chart: {chart}");
    }
}

/// Where a word of a line of the chart is drawn.
fn word(layout: &Layout, word: &str) -> Option<(f64, f64)> {
    let cell = cell(1.);
    let lines = layout.title_text.iter().zip(&layout.title).skip(1);
    lines.into_iter().find_map(|(line, rect)| {
        let before = str_width(&line[..line.find(word)?]) as f64;
        Some((
            f64::from(rect.x) + (before + 0.5) * f64::from(cell.width),
            f64::from(rect.y) + f64::from(cell.height) / 2.,
        ))
    })
}

#[test]
fn the_chart_of_the_keyboard_lies_on_the_settings_and_one_step_back_is_the_settings() {
    let mut x = settings_on_the_menu();
    open_chart(&mut x);
    let (stack, layout) = float(&mut x);
    // The chart on the settings on the menu: each drawn, each at its place.
    assert_eq!(stack.depth(), 2);
    assert_eq!(layout.chain().count(), 3);
    assert_eq!(layout.title_text[0], "Keyboard");
    assert!(layout.rows.is_empty());
    let settings = layout.parent.as_deref().expect("the settings are drawn");
    assert!(overlap(layout.panel, settings.panel));
    assert!(inside(window(VIEWPORT), layout.panel));
    for line in ["Physical positions · System", "Key scanner"] {
        assert!(layout.title_text.iter().any(|l| l == line), "{line}");
    }
    // The scanner gets the keys, and they are in the lines of the panel.
    for code in "ABCDEFGHIJLMNOPQ".chars() {
        key(&mut x, &format!("Key{code}"));
    }
    let (stack, layout) = float(&mut x);
    let seen = |layout: &Layout, code: &str| layout.title_text.iter().any(|l| l.contains(code));
    assert!(seen(&layout, "KeyQ"), "{:?}", layout.title_text);
    // More lines than the window has room for: the wheel moves them under the pointer, the
    // heading and the cross stay, and a label is clicked where it is drawn after that.
    assert!(layout.page_rows < stack.title_lines.len() - 1);
    assert!(inside(window(VIEWPORT), layout.panel));
    assert!(layout.title_text[1].contains("Back to Sessions"));
    pointed(&mut x, VIEWPORT, &moved(at(layout.title[2])));
    let one_line = WindowEvent::MouseWheel {
        device_id: DeviceId::dummy(),
        delta: winit::event::MouseScrollDelta::PixelDelta(PhysicalPosition::new(0., -18.)),
        phase: winit::event::TouchPhase::Moved,
    };
    let shell = x.shell.as_mut().unwrap();
    x.keyboard
        .pointer(0, &one_line, cell(1.), Margins::even(0), shell);
    let (_, scrolled) = float(&mut x);
    assert_eq!(scrolled.title_text[0], "Keyboard");
    assert_eq!(scrolled.close, layout.close);
    assert_eq!(scrolled.title_text[1], layout.title_text[2]);
    assert_eq!(x.keyboard.layout(0), Keys::System);
    tap(
        &mut x,
        word(&scrolled, "Dvorak").expect("the layouts are in the first line"),
    );
    assert_eq!(x.keyboard.layout(0), Keys::Dvorak);
    assert!(x.keyboard.page.scanning());
    // Esc: one step back, to the settings, which still lie on their menu.
    key(&mut x, "Escape");
    assert!(x.keyboard.page.in_preferences());
    assert_eq!(float(&mut x).0.depth(), 1);
    // The cross: the same step.
    open_chart(&mut x);
    let (_, layout) = float(&mut x);
    tap(&mut x, at(layout.close.expect("the chart has a cross")));
    assert!(x.keyboard.page.in_preferences());
    // A click on the settings under the chart, where it leaves them to be seen: the same step.
    open_chart(&mut x);
    let (_, layout) = float(&mut x);
    let under = (0..VIEWPORT.1)
        .step_by(6)
        .flat_map(|y| (0..VIEWPORT.0).step_by(6).map(move |x| (x, y)))
        .map(|(x, y)| (f64::from(x) + 1., f64::from(y) + 1.))
        .find(|p| {
            matches!(
                menu::spot(&layout, *p),
                Some(Spot::Row(1, _) | Spot::Panel(1))
            )
        })
        .expect("the settings show beside the chart");
    tap(&mut x, under);
    assert!(x.keyboard.page.in_preferences());
    // Then the settings one step back to the menu.
    key(&mut x, "Escape");
    assert!(back_on_the_menu(&x));
}

#[test]
fn the_chart_opened_by_a_command_leaves_for_the_text_and_from_roots_page_for_that_page() {
    let mut x = ui(Harness::new(Kind::Linux).tab);
    x.pointer.set_size(VIEWPORT);
    x.focused = true;
    for leave in ["Escape", "the cross", "a click beside it"] {
        x.local_action(0, xiu_command::LocalAction::Keyboard);
        assert!(x.keyboard.page.scanning() && x.keyboard.page.floats());
        // The text of the tab is drawn under it, not a page in its place.
        assert!(!x.keyboard.page.covers());
        let (stack, layout) = float(&mut x);
        assert_eq!(stack.depth(), 0, "nothing was open before it");
        assert!(layout.title_text.iter().all(|l| !l.contains("Back to")));
        match leave {
            "Escape" => key(&mut x, "Escape"),
            "the cross" => tap(&mut x, at(layout.close.expect("the chart has a cross"))),
            _ => {
                let free = beside(&x, &layout, VIEWPORT);
                tap(&mut x, free);
            }
        }
        assert!(!x.keyboard.page.active(), "{leave}");
        assert!(x.surfaces.widget().is_none(), "{leave}");
    }
    // Root's Menu page is text in the terminal. The chart opened from it leads back to it.
    x.keyboard.menu();
    assert!(x.keyboard.page.covers());
    key(&mut x, "Enter");
    assert!(x.keyboard.page.scanning() && x.keyboard.page.floats());
    for leave in ["Escape", "the cross"] {
        if leave == "Escape" {
            key(&mut x, "Escape");
        } else {
            // Opened by a click on its label in Root's page this time.
            x.keyboard.choose(0, crate::keyboard_page::Choice::Keyboard);
            assert!(x.keyboard.page.scanning());
            let (_, layout) = float(&mut x);
            tap(&mut x, at(layout.close.unwrap()));
        }
        assert!(x.keyboard.page.covers(), "{leave}");
        assert!(!x.keyboard.page.scanning(), "{leave}");
    }
    key(&mut x, "Escape");
    assert!(!x.keyboard.page.active());
}

#[test]
fn in_a_small_window_the_chart_takes_the_room_there_is_and_the_wheel_beside_it_moves_nothing() {
    let wheel = WindowEvent::MouseWheel {
        device_id: DeviceId::dummy(),
        delta: winit::event::MouseScrollDelta::LineDelta(0., -1.),
        phase: winit::event::TouchPhase::Moved,
    };
    for (viewport, roomy) in [((1400, 200), true), (pixels(WINDOWS[1], cell(1.)), false)] {
        let mut x = ui(Harness::new(Kind::Linux).tab);
        x.pointer.set_size(viewport);
        x.focused = true;
        x.local_action(0, xiu_command::LocalAction::Keyboard);
        let (stack, layout) = float_in(&mut x, viewport);
        let what = format!("{viewport:?}");
        assert!(inside(window(viewport), layout.panel), "{what}");
        assert_eq!(layout.title_text[0], "Keyboard", "{what}");
        assert!(layout.close.is_some(), "{what}");
        // Not all lines have room, and none is cut: they wrap, and the others come by scrolling.
        let lines = stack.title_lines.len() - 1;
        assert!(layout.page_rows >= 1 && layout.page_rows < lines, "{what}");
        for (line, rect) in layout.title_text.iter().zip(&layout.title) {
            assert!(inside(layout.panel, *rect), "{what}: {line:?}");
            assert!(
                str_width(line) as u32 * cell(1.).width <= rect.width,
                "{what}: {line:?} is wider than its line"
            );
            assert!(!line.ends_with('…'), "{what}: {line:?} is cut");
        }
        let turn = |x: &mut Ui, at: (f64, f64)| {
            pointed(x, viewport, &moved(at));
            let shell = x.shell.as_mut().unwrap();
            x.keyboard
                .pointer(0, &wheel, cell(1.), Margins::even(0), shell);
            float_in(x, viewport).1.title_text[1].clone()
        };
        let first = layout.title_text[1].clone();
        if roomy {
            let free = beside(&x, &layout, viewport);
            assert_eq!(turn(&mut x, free), first, "{what}");
        }
        assert_ne!(turn(&mut x, at(layout.title[1])), first, "{what}");
        // The page keys reach the last line and do not pass it. The scanner sees them too, and
        // keeps its sixteen newest, so the lines are as many as before once it is full.
        for _ in 0..40 {
            key(&mut x, "PageDown");
            float_in(&mut x, viewport);
        }
        let (stack, end) = float_in(&mut x, viewport);
        assert_eq!(end.title_text.last(), stack.title_lines.last(), "{what}");
        assert_eq!(end.title_text.len(), 1 + end.page_rows, "{what}");
    }
}
