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
    touch(&mut kb, &mut shell, Field::Profile);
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
