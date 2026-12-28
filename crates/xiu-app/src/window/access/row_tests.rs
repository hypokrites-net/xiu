//! The row of tabs at either edge of the window, the line of an address in its place, and what stands beside it.
use super::*;
use crate::tab::tests::OnceStarter;
use winit::event::{Touch, TouchPhase};
use xiu_core::controls::{RowAt, Stop};
use xiu_core::menu::Rect;

const PLACES: [RowAt; 2] = [RowAt::Bottom, RowAt::Top];

fn row_at(at: RowAt) -> (Ui, Vec<Harness>) {
    let (mut x, h) = named();
    x.shell.as_mut().unwrap().choose_row_at(at);
    show(&mut x);
    (x, h)
}

fn centre(r: Rect) -> (f64, f64) {
    (
        f64::from(r.x) + f64::from(r.width) / 2.,
        f64::from(r.y) + f64::from(r.height) / 2.,
    )
}

fn beside(row: Rect, line: Rect, at: RowAt) -> bool {
    match at {
        RowAt::Bottom => line.y + line.height <= row.y,
        RowAt::Top => line.y >= row.y + row.height,
    }
}

fn mouse(button: MouseButton, state: ElementState) -> WindowEvent {
    WindowEvent::MouseInput {
        device_id: DeviceId::dummy(),
        state,
        button,
    }
}

fn profiles(x: &mut Ui, names: &[&str]) {
    let shell = x.shell.as_mut().unwrap();
    for name in names {
        let new = xiu_command::ProfileRequest::New(name, None);
        xiu_command::Context::profile(shell, new).unwrap();
    }
}

#[test]
fn the_row_is_the_last_line_and_an_address_takes_its_place_and_nothing_elses() {
    for (at, scale) in PLACES
        .into_iter()
        .zip([1., 2.])
        .chain([(RowAt::Bottom, 2.)])
    {
        let (mut x, _h) = row_at(at);
        let size = |x: &mut Ui| {
            let (_, grid) = show_at(x, scale).unwrap();
            (grid.cols, grid.rows, grid.margins)
        };
        let before = size(&mut x);
        let row = x.widget_pointer.bars.strip().unwrap();
        let bottom = (320. * scale) as u32;
        assert_eq!(row.y + row.height == bottom, at == RowAt::Bottom);
        // Nothing but the row is there: no line for an address.
        assert_eq!(x.widget_pointer.bars.address_rect(), Rect::default());

        x.ask_address();
        assert_eq!(size(&mut x), before, "the terminal keeps its size");
        let bars = &x.widget_pointer.bars;
        assert_eq!((bars.address_rect(), bars.strip()), (row, None));
        let lines: Vec<_> = bars.suggestions().map(|(_, r)| r).collect();
        assert!(!lines.is_empty() && lines.iter().all(|line| beside(row, *line, at)));

        send(&mut x, "Esc", None);
        assert_eq!(size(&mut x), before);
        assert_eq!(x.widget_pointer.bars.strip(), Some(row));
    }
}

/// With a picture behind and with a page: what is on the row is the row's, and what is right beside it is not.
#[test]
fn the_row_stays_and_is_used_by_mouse_and_finger_while_the_text_is_hidden() {
    let tmp = Folder::new();
    let host = OnceStarter::unavailable();
    let host = launchers(&host);
    for (at, page) in [(0, false), (1, false), (0, true), (1, true)] {
        let start = || {
            let (mut x, h) = row_at(PLACES[at]);
            let before = x.widget_pointer.bars.strip().unwrap();
            if page {
                load(&mut x, &tmp, PAGE);
            }
            x.shell.as_mut().unwrap().set_overlay(false);
            show(&mut x);
            assert_eq!(x.widget_pointer.bars.strip(), Some(before));
            (x, h, before)
        };
        // The tab in front, the other one and λ.
        for id in [2, 1, CONSOLE] {
            let (mut x, h, _) = start();
            let on = centre(x.widget_pointer.bars.button(id).unwrap());
            click(&mut x, on, MouseButton::Left);
            assert!(x.shown() && x.surfaces.active_id() == id, "{id}");
            // A finger too: it opens no menu where no tab is seen in front.
            let (mut x, _h, _) = start();
            for phase in [TouchPhase::Started, TouchPhase::Ended] {
                let event = WindowEvent::Touch(Touch {
                    device_id: DeviceId::dummy(),
                    phase,
                    location: on.into(),
                    force: None,
                    id: 1,
                });
                assert!(x.bar_event(&event, &host));
            }
            assert!(x.shown() && x.surfaces.owner().is_none());
            assert_eq!(x.surfaces.active_id(), id);
            assert!(h.iter().all(|h| h.writes.try_recv().is_err()));
        }
        // The menu of a block and its cross do not show the text.
        let (mut x, _h, row) = start();
        let on = centre(x.widget_pointer.bars.button(1).unwrap());
        click(&mut x, on, MouseButton::Right);
        assert!(!x.shown() && x.surfaces.owner() == Some(Owner::Menu));
        send(&mut x, "Esc", None);
        click(&mut x, on, MouseButton::Middle);
        assert!(!x.shown() && x.surfaces.tabs.order.len() <= 2);
        // Right beside the row nothing of it is hit.
        let edge = match PLACES[at] {
            RowAt::Bottom => f64::from(row.y) - 1.,
            RowAt::Top => f64::from(row.y + row.height) + 1.,
        };
        x.widget_pointer.point = Some((on.0, edge));
        let press = mouse(MouseButton::Left, ElementState::Pressed);
        assert!(!x.bar_event(&press, &host) && !x.shown());
    }
}

/// The systems tell the focus before the press, after it, or after the whole click. λ and the circle act on that one
/// click each time, over hidden text and over a page.
#[test]
fn a_click_on_lambda_or_the_circle_acts_also_when_it_brings_the_window_back() {
    let tmp = Folder::new();
    for (focus, page, lambda) in (0..12).map(|n| (n % 3, n / 3 % 2 == 1, n / 6 == 1)) {
        let (mut x, _h) = named();
        if page {
            load(&mut x, &tmp, PAGE);
        }
        x.shell.as_mut().unwrap().set_overlay(false);
        show(&mut x);
        x.focus_lost();
        x.sync_surfaces();
        show(&mut x);
        let on = if lambda {
            centre(x.widget_pointer.bars.button(CONSOLE).unwrap())
        } else {
            symbol_at(&x, Symbol::Circle)
        };
        let moved = WindowEvent::CursorMoved {
            device_id: DeviceId::dummy(),
            position: on.into(),
        };
        let button = |state| mouse(MouseButton::Left, state);
        let steps = [
            (moved, 1000.),
            (button(ElementState::Pressed), 1020.),
            (button(ElementState::Released), 1090.),
        ];
        for (at, (event, now)) in steps.into_iter().enumerate() {
            let presented = show_at(&mut x, 1.);
            let step = match x.pointer_event(&event, now, presented) {
                Pointed::Window(outcome) => outcome.action.map_or(Step::Done, Step::Control),
                _ => Step::Done,
            };
            finish(&mut x, step);
            if at == focus {
                x.focus_gained(now + 5.);
                x.sync_surfaces();
            }
        }
        let what = format!("focus {focus}, page {page}, lambda {lambda}");
        assert!(x.shown(), "{what}");
        assert_eq!(x.surfaces.active_id() == CONSOLE, lambda, "{what}");
    }
}

#[test]
fn a_click_elsewhere_or_a_finger_brings_the_row_back_and_does_nothing_else() {
    for at in PLACES {
        for button in [MouseButton::Left, MouseButton::Right, MouseButton::Middle] {
            let (mut x, h) = row_at(at);
            // The program wants the mouse. It is not told of this click.
            feed(&h[1], &mut x, b"\x1b[?1000h\x1b[?1006h");
            let text = middle(tree(&x).document().unwrap().area.unwrap());
            x.ask_address();
            x.address_ime(&Ime::Commit("she".into()));
            click(&mut x, text, button);
            assert!(x.surfaces.address.is_none(), "{button:?}");
            assert_eq!((x.surfaces.active_id(), x.surfaces.owner()), (2, None));
            assert!(h[1].writes.try_recv().is_err(), "{button:?}");
            assert!(x.widget_pointer.bars.strip().is_some());
            // The next one is the program's, a right one with Shift.
            if button == MouseButton::Right {
                x.modifiers = ModifiersState::SHIFT;
            }
            click(&mut x, text, button);
            assert!(recv(&h[1].writes).starts_with(b"\x1b[<"), "{button:?}");
        }
    }
    // On the line itself and on one of the window's symbols it stays. The strip goes on moving the window.
    let (mut x, _h) = named();
    let host = OnceStarter::unavailable();
    let host = launchers(&host);
    let strip = (400., 8.);
    assert_eq!(
        x.pointer.layout().zone(strip.0, strip.1),
        controls::Zone::Drag
    );
    let line = centre(x.widget_pointer.bars.strip().unwrap());
    let symbol = symbol_at(&x, Symbol::Square);
    for (point, stays, taken) in [
        (line, true, true),
        (symbol, true, false),
        (strip, false, false),
    ] {
        x.ask_address();
        show(&mut x);
        x.widget_pointer.point = Some(point);
        let press = mouse(MouseButton::Left, ElementState::Pressed);
        assert_eq!(x.bar_event(&press, &host), taken, "{point:?}");
        assert_eq!(x.surfaces.address.is_some(), stays, "{point:?}");
        x.bar_press = None;
        x.surfaces.address = None;
    }

    // A finger does what the left button does.
    let (mut x, h) = named();
    let touch = |x: &mut Ui, phase, (l, t): (f64, f64)| {
        let event = WindowEvent::Touch(Touch {
            device_id: DeviceId::dummy(),
            phase,
            location: (l, t).into(),
            force: None,
            id: 7,
        });
        let presented = show_at(x, 1.);
        x.pointer_event(&event, 0., presented)
    };
    let tap = |x: &mut Ui, at| {
        for phase in [TouchPhase::Started, TouchPhase::Moved, TouchPhase::Ended] {
            assert!(matches!(touch(x, phase, at), Pointed::Taken), "{phase:?}");
        }
        show(x);
    };
    let one = centre(x.widget_pointer.bars.button(1).unwrap());
    tap(&mut x, one);
    assert_eq!(x.surfaces.active_id(), 1);
    // One that is taken from it does nothing.
    let two = centre(x.widget_pointer.bars.button(2).unwrap());
    touch(&mut x, TouchPhase::Started, two);
    touch(&mut x, TouchPhase::Cancelled, two);
    assert_eq!((x.surfaces.active_id(), x.bar_press.is_none()), (1, true));
    // On the tab in front it opens the menu, which has the address.
    tap(&mut x, one);
    assert_eq!(x.surfaces.menu.take().and_then(|m| m.of_tab), Some(1));
    let new = centre(x.widget_pointer.bars.new_tab().unwrap());
    tap(&mut x, new);
    assert!(x.surfaces.address.is_some());
    let text = middle(tree(&x).document().unwrap().area.unwrap());
    tap(&mut x, text);
    assert!(x.surfaces.address.is_none());
    assert!(h.iter().all(|h| h.writes.try_recv().is_err()));
}

fn launchers(starter: &OnceStarter) -> tabs::Launchers<'_> {
    tabs::Launchers {
        shell: starter,
        wsl: starter,
        ssh: starter,
        telnet: starter,
    }
}

#[test]
fn the_suggestions_follow_what_is_typed_and_a_click_on_one_opens_it() {
    let (mut x, _h) = named();
    profiles(&mut x, &["build-box", "Backup"]);
    let list = |x: &Ui| {
        let address = x.surfaces.address.as_ref().unwrap();
        (address.suggestions().join(","), address.chosen())
    };
    let line = |x: &Ui| {
        let address = x.surfaces.address.as_ref().unwrap();
        address.edit.text().to_owned()
    };
    send(&mut x, "Ctrl+Shift+T", None);
    assert_eq!(list(&x), ("default,build-box,Backup".into(), None));
    send(&mut x, "b", None);
    assert_eq!(list(&x), ("build-box,Backup".into(), None));
    // The keys go through those and leave them as they are.
    for (key, chosen) in [("Down", 0), ("Down", 1), ("Down", 0), ("Up", 1)] {
        send(&mut x, key, None);
        assert_eq!(list(&x), ("build-box,Backup".into(), Some(chosen)));
        let name = ["build-box", "Backup"][chosen];
        assert_eq!(line(&x), name);
        assert_eq!(node(&x, Role::MenuItem, name).state.selected, Some(true));
    }
    // Typed on, it is another word. An address has none of them, and the keys bring them all back.
    send(&mut x, "x", None);
    assert_eq!(
        (line(&x), list(&x)),
        ("Backupx".into(), (String::new(), None))
    );
    assert!(x.widget_pointer.bars.suggestions().next().is_none());
    send(&mut x, "Down", None);
    assert_eq!(list(&x), ("default,build-box,Backup".into(), Some(0)));
    // The name of a tab has nothing to be completed to.
    x.ask_name(1);
    assert_eq!(list(&x).0, "");

    for (button, at) in [
        (MouseButton::Left, RowAt::Bottom),
        (MouseButton::Left, RowAt::Top),
        (MouseButton::Right, RowAt::Bottom),
    ] {
        let host = OnceStarter::unavailable();
        x.shell.as_mut().unwrap().choose_row_at(at);
        x.ask_address();
        show(&mut x);
        let (_, place) = x.widget_pointer.bars.suggestions().nth(1).unwrap();
        // It stands where a reader is told.
        let told = node(&x, Role::MenuItem, "build-box").area.unwrap();
        assert_eq!(middle(told), centre(place));
        x.widget_pointer.point = Some(centre(place));
        let tabs = x.surfaces.tabs.order.len();
        for state in [ElementState::Pressed, ElementState::Released] {
            assert!(x.bar_event(&mouse(button, state), &launchers(&host)));
        }
        let opened = button == MouseButton::Left;
        assert_eq!(host.calls(), usize::from(opened));
        assert_eq!(x.surfaces.address.is_none(), opened);
        assert_eq!(x.surfaces.tabs.order.len(), tabs + usize::from(opened));
        if opened {
            assert_eq!(x.surfaces.tabs.current().unwrap().title(), "build-box");
        }
    }

    // The list changes under a press, before the next frame or after it: nothing else is opened.
    let host = OnceStarter::unavailable();
    x.ask_address();
    show(&mut x);
    let (_, first) = x.widget_pointer.bars.suggestions().next().unwrap();
    x.widget_pointer.point = Some(centre(first));
    x.bar_event(
        &mouse(MouseButton::Left, ElementState::Pressed),
        &launchers(&host),
    );
    x.address_ime(&Ime::Commit("bac".into()));
    show(&mut x);
    let release = mouse(MouseButton::Left, ElementState::Released);
    // The only one left has not come under the pointer, or it is another one than the pressed.
    let (_, only) = x.widget_pointer.bars.suggestions().next().unwrap();
    x.widget_pointer.point = Some(centre(only));
    assert!(x.bar_event(&release, &launchers(&host)));
    assert_eq!((host.calls(), x.surfaces.address.is_some()), (0, true));
}

#[test]
fn what_comes_while_an_address_is_typed_is_told_after_it() {
    let (mut x, _h) = named();
    send(&mut x, "Ctrl+Shift+T", None);
    x.surfaces.message = Some("See Root.".into());
    send(&mut x, "a", None);
    assert!(x.widget_pointer.bars.message().is_none());
    send(&mut x, "Esc", None);
    assert!(x.widget_pointer.bars.message().is_some());
    node(&x, Role::Message, "See Root.");
    // The next key goes on from it.
    send(&mut x, "Ctrl+Shift+F6", None);
    assert!(x.widget_pointer.bars.message().is_none());
}

#[test]
fn the_menu_of_a_tab_has_its_address_and_opens_away_from_the_row() {
    for at in PLACES {
        let open = |id: u64| {
            let (mut x, h) = row_at(at);
            let block = x.widget_pointer.bars.button(id).unwrap();
            click(&mut x, centre(block), MouseButton::Right);
            assert_eq!(x.surfaces.active_id(), 2, "nothing is selected");
            let panel = x.widget_pointer.layout.as_ref().unwrap().panel;
            let edge = match at {
                RowAt::Bottom => (panel.x, panel.y + panel.height),
                RowAt::Top => (panel.x, panel.y),
            };
            let row = match at {
                RowAt::Bottom => block.y,
                RowAt::Top => block.y + block.height,
            };
            assert_eq!(edge, (block.x, row), "{at:?}");
            (x, h)
        };
        let (mut x, _h) = open(1);
        let menu = node(&x, Role::Menu, "running");
        assert_eq!(menu.description, "shell://");
        assert_eq!(ask(&mut x, Role::MenuItem, "Rename…", Action::Press), "");
        show(&mut x);
        assert_eq!(focus(&x), "Name of the tab");
        send(&mut x, "z Enter", None);
        assert_eq!(x.surfaces.tabs.order[0].title(), "z");

        let (mut x, _h) = open(1);
        assert_eq!(ask(&mut x, Role::MenuItem, "Close tab", Action::Press), "");
        let closing = |x: &Ui, n: usize| {
            let tab = x.surfaces.tabs.order[n].pty.as_ref().unwrap();
            tab.status() == Some("closing")
        };
        assert_eq!((closing(&x, 0), closing(&x, 1)), (true, false));
        assert_eq!(x.surfaces.active_id(), 2);

        // The keys that close a tab mean the one of the menu, not the window and not the tab in front.
        let (mut x, _h) = open(1);
        assert!(x.closes_tab());
        send(&mut x, "Ctrl+Shift+W", None);
        assert_eq!((closing(&x, 0), closing(&x, 1)), (true, false));
        let (mut x, _h) = open(0);
        assert!(x.closes_tab());
        send(&mut x, "Ctrl+Shift+W", None);
        assert_eq!((closing(&x, 0), closing(&x, 1)), (false, false));
        x.open_menu();
        assert!(!x.closes_tab());
        // A tab that ends takes its menu with it, and no other's.
        for (gone, left) in [(1, None), (2, Some(Owner::Menu))] {
            let (mut x, _h) = named();
            x.shell.as_mut().unwrap().choose_row_at(at);
            x.select_id(ROOT);
            show(&mut x);
            x.open_tab_menu(1);
            x.retire(gone);
            assert_eq!(x.surfaces.owner(), left, "{gone}");
        }

        // λ has nothing to rename or to close.
        let (mut x, _h) = open(0);
        let menu = node(&x, Role::Menu, "Console");
        assert_eq!(menu.description, "not started shell://");
        assert_eq!(menu.children.len(), 2);
        assert_eq!(ask(&mut x, Role::MenuItem, "New tab…", Action::Press), "");
        show(&mut x);
        assert_eq!(focus(&x), "URL or profile");
        let (mut x, _h) = open(0);
        let commands = "Commands of Xiu";
        assert_eq!(ask(&mut x, Role::MenuItem, commands, Action::Press), "");
        assert_eq!(x.surfaces.active_id(), ROOT);

        // The row moves from under it: the menu goes, and that of the terminal stays where it was.
        let (mut x, _h) = open(1);
        x.reflow(None);
        assert!(x.surfaces.owner().is_none());
        x.key_menu(0);
        x.reflow(None);
        assert!(x.surfaces.owner().is_some());
    }
}

#[test]
fn a_block_tells_its_address_and_state_when_the_pointer_or_the_keys_rest_on_it() {
    let (mut x, _h) = named();
    let hint = |x: &Ui| {
        let hint = x.surfaces.hint(&x.widget_pointer, x.pointer.focus);
        hint.map(|(stop, text)| (stop, text.replace("  ·  ", " / ")))
    };
    let to = |x: &mut Ui, at: (f64, f64), now: f64| {
        let event = WindowEvent::CursorMoved {
            device_id: DeviceId::dummy(),
            position: at.into(),
        };
        let presented = show_at(x, 1.);
        let _ = x.pointer_event(&event, now, presented);
    };
    let tick = |x: &mut Ui, now| x.widget_pointer.tick(&mut x.surfaces, now);
    let of = |id, text: &str| Some((Stop::Tab(id), text.to_owned()));
    let one = centre(x.widget_pointer.bars.button(1).unwrap());
    let two = centre(x.widget_pointer.bars.button(2).unwrap());
    let new = centre(x.widget_pointer.bars.new_tab().unwrap());
    // Not at once, and once it is due the window wakes for it.
    to(&mut x, one, 1000.);
    assert_eq!(
        (hint(&x), x.widget_pointer.rest_deadline()),
        (None, Some(1300))
    );
    to(&mut x, (one.0 + 1., one.1), 1200.);
    assert!(!tick(&mut x, 1299) && hint(&x).is_none());
    assert!(tick(&mut x, 1300));
    assert_eq!(hint(&x), of(1, "running / shell://"));
    assert!(!tick(&mut x, 1400) && x.widget_pointer.rest_deadline().is_none());
    // It goes with the pointer.
    to(&mut x, two, 1500.);
    assert_eq!(hint(&x), None);
    tick(&mut x, 1800);
    assert_eq!(hint(&x), of(2, "running / shell://"));
    to(&mut x, new, 2000.);
    tick(&mut x, 2300);
    let shortcut = "New tab / Ctrl+Shift+T".to_owned();
    assert_eq!(hint(&x), Some((Stop::NewTab, shortcut)));
    let text = middle(tree(&x).document().unwrap().area.unwrap());
    to(&mut x, text, 2400.);
    assert_eq!((hint(&x), x.widget_pointer.rest_deadline()), (None, None));
    // A selection that is drawn down to the row has the pointer.
    let presented = show_at(&mut x, 1.);
    let press = mouse(MouseButton::Left, ElementState::Pressed);
    let _ = x.pointer_event(&press, 2450., presented);
    assert!(x.captures_pointer());
    to(&mut x, one, 2500.);
    assert_eq!(x.widget_pointer.rest_deadline(), None);
    let release = mouse(MouseButton::Left, ElementState::Released);
    let _ = x.pointer_event(&release, 2550., presented);
    // A press takes it away, and so does all that has the keys instead.
    type Over = fn(&mut Ui);
    let over: [(&str, Over); 4] = [
        ("a click", |x| {
            let presented = show_at(x, 1.);
            let press = mouse(MouseButton::Middle, ElementState::Pressed);
            let _ = x.pointer_event(&press, 5000., presented);
        }),
        ("a menu", |x| x.open_menu()),
        ("an address", |x| x.ask_address()),
        ("the settings", |x| {
            x.open_preferences();
            x.follow_overlay();
        }),
    ];
    for (what, over) in over {
        let (mut x, _h) = named();
        to(&mut x, one, 1000.);
        tick(&mut x, 1300);
        assert!(hint(&x).is_some());
        over(&mut x);
        assert_eq!(hint(&x), None, "{what}");
    }
    // The keys, on the block or on its cross.
    let (mut x, _h) = named();
    for (keys, id) in [("Ctrl+Shift+F6 End Tab Tab", 1), ("Tab", 1), ("Tab", 2)] {
        send(&mut x, keys, None);
        assert_eq!(hint(&x), of(id, "running / shell://"), "{keys}");
    }
    send(&mut x, "Esc", None);
    assert_eq!(hint(&x), None);
}

/// A plot is a few bars and a number: what it is of stands in its hint. A block without words takes no notice of the
/// pointer, and no frame is drawn for it.
#[test]
fn a_plug_in_that_has_words_says_them_when_the_pointer_rests_on_it() {
    use crate::window::row;
    let (mut x, _h) = named();
    let block = |plugin, text: &str, hint: &str| row::Block {
        plugin,
        ground: xiu_render::Ground::Well,
        items: vec![row::Item {
            show: row::Show::Text(text.into()),
            ink: xiu_render::Ink::Calm,
            bold: false,
            rank: 1,
        }],
        hint: hint.into(),
    };
    x.surfaces.row.give(row::Facts {
        blocks: vec![
            block("gpu", "25.0%", "One  ·  25.0% busy"),
            block("time", "19:36", ""),
        ],
        programs: Vec::new(),
    });
    show(&mut x);
    let right = x.widget_pointer.bars.right().expect("room for both");
    let line = centre(right).1;
    let to = |x: &mut Ui, left: f64, now: f64| {
        let event = WindowEvent::CursorMoved {
            device_id: DeviceId::dummy(),
            position: (left, line).into(),
        };
        let presented = show_at(x, 1.);
        let _ = x.pointer_event(&event, now, presented);
        x.widget_pointer.tick(&mut x.surfaces, now as u64 + 300)
    };
    let hint = |x: &Ui| x.surfaces.hint(&x.widget_pointer, x.pointer.focus);
    let first = f64::from(right.x);
    let last = (right.x..right.x + right.width)
        .map(f64::from)
        .find(|&left| x.widget_pointer.bars.plugin_hit(left, line) == Some(1))
        .expect("the time is there");
    assert!(to(&mut x, first, 1000.));
    let words = (Stop::Plugin(0), "One  ·  25.0% busy".to_owned());
    assert_eq!(hint(&x), Some(words));
    show(&mut x);
    let place = x.widget_pointer.bars.hint().expect("it is drawn");
    assert!(place.y < right.y && place.x <= right.x);
    // Nothing there is pressed.
    click(&mut x, (first, line), MouseButton::Left);
    assert_eq!((x.surfaces.active_id(), x.surfaces.owner()), (2, None));
    assert!(!to(&mut x, last, 2000.));
    assert_eq!((hint(&x), x.widget_pointer.rest_deadline()), (None, None));
    assert!(to(&mut x, first, 3000.), "the click is not in the way");
}

#[test]
fn a_tab_behind_shows_that_it_asks_and_that_it_ended() {
    let (mut x, h) = named();
    let state = |x: &Ui, n: usize| -> &'static str { x.surfaces.tabs.order[n].shown_state() };
    x.paste_in_tab(0, "one\ntwo");
    assert_eq!((state(&x, 0), state(&x, 1)), ("running", "asks"));
    x.select_id(1);
    x.sync_surfaces();
    let hidden = |x: &Ui| x.surfaces.tab_lines(2).unwrap().join(" ");
    // The question of a paste goes with its tab, that of a close waits behind the others.
    assert_eq!(state(&x, 1), "running");
    *h[1].running.lock().unwrap() = None;
    x.select_id(2);
    x.request_next_close(CloseTarget::Tab);
    x.select_id(1);
    assert_eq!((state(&x, 1), hidden(&x)), ("asks", "asks shell://".into()));
    // The commands go on naming what the program does.
    let summary = &x.surfaces.tabs.summaries()[1];
    assert_eq!(summary.state, "running");
    h[0].output.send(Vec::new()).unwrap();
    h[0].exit.send(xiu_pty::Ended::Exit(0)).unwrap();
    while !x.surfaces.tabs.as_ref().unwrap().ended() {
        recv(&h[0].wakes);
        x.tab_wake(1);
    }
    assert_eq!(state(&x, 0), "ended");
}

#[test]
fn what_the_window_says_stands_beside_the_row_and_covers_nothing_of_it() {
    for at in PLACES {
        let (mut x, _h) = row_at(at);
        for (what, say) in [
            (
                "a message",
                (|x| x.surfaces.message = Some("Tab unknown".into())) as fn(&mut Ui),
            ),
            ("a page", |x| {
                x.surfaces.page_notice = Some("No page".into())
            }),
            ("a program that hangs", |x| {
                let tab = x.surfaces.tabs.as_mut().unwrap();
                tab.viewer_notice(0, "Paste failed".into());
            }),
        ] {
            say(&mut x);
            show(&mut x);
            let bars = &x.widget_pointer.bars;
            let row = bars.strip().expect("the row stays");
            let line = bars.message().expect(what);
            assert!(beside(row, line, at), "{what}");
            let t = tree(&x);
            let told = t.nodes.iter().find(|n| n.role == Role::Message).unwrap();
            assert_eq!(middle(told.area.unwrap()), centre(line), "{what}");
            x.surfaces.message = None;
            x.surfaces.page_notice = None;
        }
        // The title of a page has the title strip, and the row still says what the tabs are.
        load(&mut x, &Folder::new(), PAGE);
        x.surfaces.page_name = Some("index.html".into());
        show(&mut x);
        assert!(x.widget_pointer.bars.button(1).is_some());
        let name = node(&x, Role::Label, "index.html");
        let ((_, top), (_, bottom)) = name.area.unwrap();
        let title = f64::from(margins(1.).top);
        assert!(top >= 0. && bottom <= title, "{top} {bottom}");
    }
}

#[test]
fn the_place_of_the_row_is_a_setting_and_a_command_that_are_kept() {
    let (mut x, _h) = named();
    assert_eq!(x.store.load_tabs().unwrap(), None);
    x.open_preferences();
    show(&mut x);
    let row = |x: &Ui| node(x, Role::Setting, "Row of tabs").value;
    assert_eq!(row(&x).as_deref(), Some("bottom"));
    for value in ["top", "bottom"] {
        ask(&mut x, Role::Setting, "Row of tabs", Action::Press);
        show(&mut x);
        assert_eq!(row(&x).as_deref(), Some(value));
        let kept = x.store.load_tabs().unwrap();
        assert_eq!(kept.map(RowAt::name), Some(value));
    }
    let shell = x.shell.as_mut().unwrap();
    assert!(xiu_command::Context::set_row_at(shell, "top"));
    x.sync_surfaces();
    show(&mut x);
    assert_eq!(row(&x).as_deref(), Some("top"));
    assert_eq!(x.store.load_tabs().unwrap(), Some(RowAt::Top));
    // Left and Right change it as Enter does.
    ask(&mut x, Role::Setting, "Row of tabs", Action::Focus);
    for (key, value) in [("ArrowRight", "bottom"), ("ArrowLeft", "top")] {
        press(&mut x, key, NONE);
        show(&mut x);
        assert_eq!(row(&x).as_deref(), Some(value), "{key}");
    }
}
