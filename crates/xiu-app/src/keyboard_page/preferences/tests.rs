use super::*;
use crate::keyboard::{Keyboard, Route};
use crate::window::tests::stroke;
use winit::dpi::PhysicalPosition;
use winit::event::{DeviceId, ElementState, MouseButton, Touch, TouchPhase, WindowEvent};
use xiu_core::frame::Retry;
use xiu_core::grid::{CellSize, Margins};
use xiu_core::shell::{Effect, ShellInfo};

const CELL: CellSize = CellSize {
    width: 9,
    height: 16,
};

fn shell() -> Shell {
    Shell::new(ShellInfo {
        version: "1".into(),
        renderer: "test".into(),
        adapter: String::new(),
        account: "test".into(),
    })
}

fn draw(page: &mut KeyboardPage, shell: &Shell, outcome: FrameOutcome, size: (u32, u32)) {
    page.sync(shell);
    let panel = page.panel.as_mut().unwrap();
    let geometry = menu::layout(
        &panel.state.menu,
        size,
        CELL,
        1.,
        menu::Anchor::Center,
        |_| 1,
    );
    panel.present(outcome, geometry);
}

fn at(page: &KeyboardPage, field: Field) -> PhysicalPosition<f64> {
    let panel = page.panel.as_ref().unwrap();
    let layout = panel.presented.as_ref().unwrap();
    let i = panel
        .state
        .menu
        .items
        .iter()
        .position(|row| row.action == Action::Preference(field))
        .unwrap();
    let row = layout.rows[i - layout.first_item];
    PhysicalPosition::new(f64::from(row.x + 2), f64::from(row.y + 2))
}

fn arrow(page: &KeyboardPage, field: Field, more: bool) -> PhysicalPosition<f64> {
    let panel = page.panel.as_ref().unwrap();
    let action = Action::Preference(field);
    let mut rows = panel.state.menu.items.iter();
    let i = rows.position(|row| row.action == action).unwrap();
    let pair = panel.presented.as_ref().unwrap().arrows(i).unwrap();
    let target = pair[usize::from(more)].target;
    PhysicalPosition::new(
        f64::from(target.x + target.width / 2),
        f64::from(target.y + target.height / 2),
    )
}

#[test]
fn ten_clicks_on_an_arrow_are_ten_steps_and_a_click_beside_it_none() {
    let mut kb = Keyboard::default();
    let mut shell = shell();
    kb.page.preferences();
    let button = |state| WindowEvent::MouseInput {
        device_id: DeviceId::dummy(),
        button: MouseButton::Left,
        state,
    };
    let click = |kb: &mut Keyboard, shell: &mut Shell, position| {
        for event in [
            WindowEvent::CursorMoved {
                device_id: DeviceId::dummy(),
                position,
            },
            button(ElementState::Pressed),
            button(ElementState::Released),
        ] {
            send(kb, shell, event);
        }
    };
    let percent = |shell: &Shell| xiu_command::Context::opacity(shell).percent;
    for size in [(900, 620), (300, 120)] {
        kb.page.preferences();
        kb.page.panel = None;
        xiu_command::Context::set_opacity(&mut shell, xiu_command::Opacity::SOLID);
        for _ in 0..7 {
            press(&mut kb, &mut shell, "ArrowDown");
        }
        press(&mut kb, &mut shell, "Enter");
        // With and without a frame between the clicks.
        for drawn in [true, false] {
            let before = percent(&shell);
            draw(&mut kb.page, &shell, FrameOutcome::Presented, size);
            let less = arrow(&kb.page, Field::Opacity, false);
            let more = arrow(&kb.page, Field::Opacity, true);
            for n in 1..=10 {
                click(&mut kb, &mut shell, less);
                assert_eq!(percent(&shell), before - 5 * n);
                if drawn {
                    draw(&mut kb.page, &shell, FrameOutcome::Presented, size);
                }
            }
            for _ in 0..5 {
                click(&mut kb, &mut shell, more);
            }
            for _ in 0..12 {
                click(&mut kb, &mut shell, less);
            }
            assert_eq!(percent(&shell), 30);
            assert!(!kb.page.over_arrow(), "it leads nowhere");
            for _ in 0..20 {
                click(&mut kb, &mut shell, more);
            }
            assert_eq!(percent(&shell), 100);
            assert!(!kb.page.over_arrow());
            // The value between them and the name: the row, and no change.
            let mut between = less;
            between.x = (less.x + more.x) / 2.;
            for at in [between, at(&kb.page, Field::Opacity)] {
                press(&mut kb, &mut shell, "End");
                draw(&mut kb.page, &shell, FrameOutcome::Presented, size);
                if size.0 == 300 {
                    press(&mut kb, &mut shell, "Home");
                    draw(&mut kb.page, &shell, FrameOutcome::Presented, size);
                }
                click(&mut kb, &mut shell, at);
                assert_eq!(kb.page.panel.as_ref().unwrap().state.menu.focus, 0);
                assert_eq!(percent(&shell), 100);
            }
            let hand = |kb: &mut Keyboard, shell: &mut Shell, position| {
                draw(&mut kb.page, shell, FrameOutcome::Presented, size);
                let device_id = DeviceId::dummy();
                let moved = WindowEvent::CursorMoved {
                    device_id,
                    position,
                };
                send(kb, shell, moved);
                kb.page.over_arrow()
            };
            assert!(hand(&mut kb, &mut shell, less));
            assert!(!hand(&mut kb, &mut shell, between));
        }
    }
}

fn send(kb: &mut Keyboard, shell: &mut Shell, event: WindowEvent) {
    kb.pointer(
        5,
        &event,
        CELL,
        Margins {
            left: 8,
            top: 40,
            right: 8,
            bottom: 8,
        },
        shell,
    );
}

#[test]
fn a_missed_frame_cannot_move_a_click_or_revive_a_stale_target() {
    let mut kb = Keyboard::default();
    let mut shell = shell();
    kb.page.preferences();
    let button = |state| WindowEvent::MouseInput {
        device_id: DeviceId::dummy(),
        button: MouseButton::Left,
        state,
    };
    let mouse = |position| WindowEvent::CursorMoved {
        device_id: DeviceId::dummy(),
        position,
    };
    draw(&mut kb.page, &shell, FrameOutcome::Presented, (900, 620));
    let bell = at(&kb.page, Field::Bell);
    let new = at(&kb.page, Field::New);
    send(&mut kb, &mut shell, mouse(new));
    send(&mut kb, &mut shell, button(ElementState::Pressed));
    send(&mut kb, &mut shell, mouse(bell));
    send(&mut kb, &mut shell, button(ElementState::Released));
    assert!(shell.take_profile_change().is_none());
    assert!(!kb.page.editing());
    send(&mut kb, &mut shell, button(ElementState::Pressed));
    draw(
        &mut kb.page,
        &shell,
        FrameOutcome::Missed(Retry::Now),
        (250, 120),
    );
    send(&mut kb, &mut shell, button(ElementState::Released));
    assert!(!shell.profiles().get("default").unwrap().bell);
    // No successful presentation since this panel changed.
    send(&mut kb, &mut shell, button(ElementState::Pressed));
    send(&mut kb, &mut shell, button(ElementState::Released));
    assert!(!shell.profiles().get("default").unwrap().bell);
    draw(&mut kb.page, &shell, FrameOutcome::Presented, (900, 620));
    send(&mut kb, &mut shell, button(ElementState::Pressed));
    shell
        .profile_command(&["new", "other"].map(String::from))
        .unwrap();
    send(&mut kb, &mut shell, button(ElementState::Released));
    assert!(!shell.profiles().get("default").unwrap().bell);
    assert!(kb.page.panel.as_ref().unwrap().state.menu.title_lines[1].contains("changed"));
}

#[test]
fn touch_requires_the_same_finger_and_row_without_scroll_or_cancellation() {
    use TouchPhase::*;
    let mut kb = Keyboard::default();
    let mut shell = shell();
    kb.page.preferences();
    draw(&mut kb.page, &shell, FrameOutcome::Presented, (820, 600));
    let location = at(&kb.page, Field::New);
    let other = at(&kb.page, Field::Delete);
    let touch = |id, phase, location| {
        WindowEvent::Touch(Touch {
            device_id: DeviceId::dummy(),
            phase,
            location,
            force: None,
            id,
        })
    };
    for e in [
        touch(7, Started, location),
        touch(8, Ended, location),
        touch(7, Cancelled, location),
        touch(7, Started, location),
        touch(7, Moved, other),
        touch(7, Ended, location),
        touch(7, Started, location),
        touch(7, Ended, other),
    ] {
        send(&mut kb, &mut shell, e);
        assert!(!kb.page.editing());
    }
    for phase in [Started, Ended] {
        send(&mut kb, &mut shell, touch(8, phase, location));
    }
    assert!(kb.page.editing());
    assert!(shell.take_profile_change().is_none());
}

fn press(kb: &mut Keyboard, shell: &mut Shell, name: &str) {
    assert!(matches!(
        kb.route(shell, &stroke(name, name), 0),
        Route::Taken(Effect::Redraw)
    ));
}

#[test]
fn profile_arrows_cycle_in_place_and_touch_edits_the_selected_font() {
    let mut kb = Keyboard::default();
    let mut shell = shell();
    shell
        .profile_command(&["new", "work"].map(String::from))
        .unwrap();
    kb.page.preferences();
    let selected = |kb: &Keyboard, name: &str| {
        kb.page.panel.as_ref().unwrap().state.menu.items[0]
            .label
            .contains(name)
    };
    press(&mut kb, &mut shell, "ArrowRight");
    assert!(selected(&kb, "work"));
    press(&mut kb, &mut shell, "ArrowLeft");
    assert!(selected(&kb, "default"));
    let touch = |kb: &mut Keyboard, shell: &mut Shell, field| {
        draw(&mut kb.page, shell, FrameOutcome::Presented, (900, 620));
        let location = at(&kb.page, field);
        for phase in [TouchPhase::Started, TouchPhase::Ended] {
            send(
                kb,
                shell,
                WindowEvent::Touch(Touch {
                    device_id: DeviceId::dummy(),
                    phase,
                    location,
                    force: None,
                    id: 5,
                }),
            );
        }
        assert!(kb.page.panel.as_ref().unwrap().presented.is_none());
    };
    touch(&mut kb, &mut shell, Field::Details);
    // The name chooses the row, and a finger on the arrow is one on.
    let tap = |kb: &mut Keyboard, shell: &mut Shell, location| {
        for phase in [TouchPhase::Started, TouchPhase::Ended] {
            send(
                kb,
                shell,
                WindowEvent::Touch(Touch {
                    device_id: DeviceId::dummy(),
                    phase,
                    location,
                    force: None,
                    id: 5,
                }),
            );
        }
    };
    draw(&mut kb.page, &shell, FrameOutcome::Presented, (900, 620));
    let name = at(&kb.page, Field::Profile);
    tap(&mut kb, &mut shell, name);
    assert!(selected(&kb, "default"));
    let next = arrow(&kb.page, Field::Profile, true);
    tap(&mut kb, &mut shell, next);
    assert!(selected(&kb, "work"));
    touch(&mut kb, &mut shell, Field::Font);
    assert!(kb.page.editing());
    kb.page.insert(&shell, "Test Mono");
    press(&mut kb, &mut shell, "Enter");
    assert_eq!(
        shell.profiles().get("work").unwrap().font.as_deref(),
        Some("Test Mono")
    );
    assert_eq!(shell.profiles().get("default").unwrap().font, None);
    press(&mut kb, &mut shell, "Escape");
    assert!(kb.page.in_preferences());
    assert!(selected(&kb, "work"));
}

#[test]
fn the_menu_edits_one_field_and_returns_from_the_live_keyboard_section() {
    let mut kb = Keyboard::default();
    let mut shell = shell();
    kb.menu();
    for key in ["Tab", "Enter", "End", "ArrowUp", "ArrowUp", "Enter"] {
        press(&mut kb, &mut shell, key);
    }
    assert!(kb.page.editing());
    kb.page.preedit = "draft".into();
    for text in ["bad\nprofile delete default", "work"] {
        kb.page.insert(&shell, text);
        assert!(kb.page.preedit.is_empty());
    }
    let mut letter = stroke("KeyA", "a");
    letter.text = Some("a".into());
    kb.route(&mut shell, &letter, 0);
    press(&mut kb, &mut shell, "Backspace");
    kb.page.insert(&shell, "b");
    press(&mut kb, &mut shell, "ArrowLeft");
    press(&mut kb, &mut shell, "Delete");
    press(&mut kb, &mut shell, "Enter");
    assert!(shell.profiles().get("work").is_some());
    for key in ["End", "ArrowUp", "ArrowUp", "ArrowUp", "Enter"] {
        press(&mut kb, &mut shell, key);
    }
    assert!(kb.page.scanning());
    press(&mut kb, &mut shell, "ArrowRight");
    assert_eq!(kb.saved(), xiu_term::layout::Layout::Us);
    // The chart lies on the text: the lines are the page's own, and the text stays the shell's.
    let chart = kb.page.view(shell.grid(), kb.saved(), None).unwrap();
    assert!(
        chart
            .rows
            .iter()
            .any(|r| r.text.contains("Back to Sessions"))
    );
    assert!(kb.page.floats());
    let under = kb.view(&shell, 0);
    assert!(
        under
            .rows
            .iter()
            .all(|r| !r.text.contains("Back to Sessions"))
    );
    press(&mut kb, &mut shell, "Escape");
    assert!(kb.page.in_preferences() && kb.page.events.is_empty());
    press(&mut kb, &mut shell, "Escape");
    assert!(kb.page.page == Page::Menu && kb.page.sessions_focused);
    press(&mut kb, &mut shell, "Escape");
    assert!(!kb.page.active());
    assert_eq!(shell.input().0, "");
}

#[test]
fn keyboard_field_and_buttons_handle_space_independently() {
    let mut kb = Keyboard::default();
    let mut shell = shell();
    kb.page.preferences();
    for name in ["s", "t", "Space"] {
        kb.route(&mut shell, &stroke(name, name), 0);
    }
    assert!(kb.page.editing());
    kb.page.insert(&shell, "修 e\u{301}lan");
    let mut select = stroke("ArrowLeft", "ArrowLeft");
    select.mods = ModifiersState::CONTROL | ModifiersState::SHIFT;
    kb.route(&mut shell, &select, 1);
    kb.route(&mut shell, &stroke("Space", " "), 2);
    assert_eq!(
        kb.page
            .panel
            .as_mut()
            .unwrap()
            .state
            .editor()
            .unwrap()
            .text(),
        "修  "
    );
    let mut back = stroke("Tab", "Tab");
    back.mods = ModifiersState::SHIFT;
    kb.route(&mut shell, &back, 3);
    kb.route(&mut shell, &stroke("Space", " "), 4);
    let state = &kb.page.panel.as_ref().unwrap().state;
    assert!(!state.editing());
    assert_eq!(
        state.menu.items[state.menu.focus].action,
        Action::Preference(Field::Folder)
    );
}
