use super::*;
use crate::tab::tests::Harness;
use crate::window::tests::{recv, stroke, ui};
use winit::event::{DeviceId, MouseButton};
use xiu_core::frame::Retry;
use xiu_core::grid::{CellSize, Margins};
use xiu_pty::lifecycle::Kind;

const SIZE: (u32, u32) = (800, 512);
const CTRL: ModifiersState = ModifiersState::CONTROL;

fn frame(pose: Pose) -> (Camera, Grid) {
    let grid = Grid {
        margins: Margins::even(8),
        cell: CellSize {
            width: 10,
            height: 20,
        },
        rows: 24,
        cols: 78,
    };
    (Camera::new(SIZE, pose).unwrap(), grid)
}

fn window(tab: Tab) -> Xiu<()> {
    let mut x = ui(tab);
    x.pointer.set_size(SIZE);
    x.set_modifiers(CTRL);
    finish(&mut x, FrameOutcome::Presented);
    x
}

fn finish(x: &mut Xiu<()>, outcome: FrameOutcome) {
    let view = x
        .surfaces
        .tabs
        .as_ref()
        .filter(|_| x.tab_visible())
        .map(|tab| {
            tab.state.with(|s| {
                PresentedTab::new(
                    tab.id,
                    &s.term,
                    &TermExtras {
                        scroll_top: s.scroll.anchor,
                        history_epoch: s.history_epoch,
                        ..Default::default()
                    },
                )
            })
        });
    x.scene_frame_done(outcome, view);
}

fn moved(point: Point) -> WindowEvent {
    WindowEvent::CursorMoved {
        device_id: DeviceId::dummy(),
        position: PhysicalPosition::new(point.0, point.1),
    }
}

fn button(state: ElementState) -> WindowEvent {
    WindowEvent::MouseInput {
        device_id: DeviceId::dummy(),
        state,
        button: MouseButton::Left,
    }
}

fn send(x: &mut Xiu<()>, frame: (Camera, Grid), event: WindowEvent) {
    send_at(x, frame, event, 0);
}

fn send_at(x: &mut Xiu<()>, frame: (Camera, Grid), event: WindowEvent, now: u64) {
    x.widget_pointer
        .event(&mut x.surfaces, x.pointer.layout(), &event);
    pointer(&mut x.pointer, &event, now as f64);
    x.scene_pointer(&event, Some(frame), now);
}

#[test]
fn keyboard_choices_stay_under_flat_hits_and_dismissing_restores_a_settled_turn() {
    let mut x = window(Harness::new(Kind::Linux).tab);
    x.switch_root();
    finish(&mut x, FrameOutcome::Presented);
    let flat = frame(Pose::FLAT);
    send(&mut x, flat, moved((300., 150.)));
    send(&mut x, flat, button(ElementState::Pressed));
    send(&mut x, flat, moved((510., 250.)));
    let wheel = MouseScrollDelta::LineDelta(0., -1.);
    assert!(x.scene_wheel(wheel, 20, false, 0));
    let saved = x.scene_pose();
    assert_ne!(saved, Pose::FLAT);
    x.keyboard.menu();
    x.sync_surfaces();
    assert!(x.motion.drag.is_none() && x.motion.wheel_idle.is_none());
    assert_eq!(x.scene_pose(), Pose::FLAT);
    let view = x.keyboard.view(x.shell.as_ref().unwrap(), 1);
    assert!(view.rows[1].text.contains("[Keyboard]"));
    finish(&mut x, FrameOutcome::Presented);
    let grid = flat.1;
    for event in [
        moved((43., 38.)),
        button(ElementState::Pressed),
        button(ElementState::Released),
    ] {
        x.keyboard.pointer(
            1,
            &event,
            grid.cell,
            grid.margins,
            x.shell.as_mut().unwrap(),
        );
        send(&mut x, flat, event);
    }
    assert!(x.keyboard.page.scanning());
    assert_eq!(x.scene_pose(), Pose::FLAT);
    assert!(!x.scene_wheel(wheel, 20, false, 2));
    finish(&mut x, FrameOutcome::Presented);
    x.keyboard.dismiss();
    x.sync_surfaces();
    assert_eq!(x.scene_pose(), saved);
    finish(&mut x, FrameOutcome::Missed(Retry::Now));
    assert!(x.motion.refresh);
    finish(&mut x, FrameOutcome::Presented);
    assert!(!x.motion.refresh);
}

#[test]
fn held_or_missed_tab_cannot_report_a_root_or_hidden_grid_or_scroll_an_unseen_tab() {
    let h = Harness::new(Kind::Linux);
    let mut x = window(h.tab);
    let flat = frame(Pose::FLAT);
    let tab = x.surfaces.tabs.as_ref().unwrap().state.clone();
    let wheel = MouseScrollDelta::LineDelta(0., 1.);
    send(&mut x, flat, moved((163., 118.)));
    for hidden in [false, true] {
        if hidden {
            x.shell.as_mut().unwrap().set_overlay(false);
        } else {
            x.switch_root();
        }
        finish(&mut x, FrameOutcome::Presented);
        if hidden {
            x.shell.as_mut().unwrap().set_overlay(true);
        } else {
            x.switch_root();
        }
        tab.with(|s| s.term.advance(b"\x1b[?1002h\x1b[?1006h"));
        send(&mut x, flat, button(ElementState::Pressed));
        send(&mut x, flat, button(ElementState::Released));
        finish(&mut x, FrameOutcome::Missed(Retry::Now));
        x.tab_wheel_at(wheel, Some(flat), 1);
        assert_eq!(x.scene, Scene::default());
        tab.with(|s| {
            s.term.advance(b"\x1b[?1002l");
            s.term.advance(&b"history\r\n".repeat(30));
        });
        x.set_modifiers(ModifiersState::empty());
        x.tab_wheel_at(wheel, Some(flat), 2);
        assert!(tab.with(|s| s.scroll.anchor.is_none()));
        tab.with(|s| s.term.advance(b"\x1b[?1002h"));
        finish(&mut x, FrameOutcome::Presented);
        finish(&mut x, FrameOutcome::Missed(Retry::Now));
        x.set_modifiers(CTRL);
        x.tab_wheel_at(wheel, Some(flat), 3);
        x.surfaces.tabs.as_mut().unwrap().ime_commit("fence");
        assert_eq!(recv(&h.writes), b"\x1b[<80;16;6M");
        assert_eq!(recv(&h.writes), b"fence");
    }
}

#[test]
fn only_visible_content_turns_and_drag_release_refreshes_without_resizing() {
    let h = Harness::new(Kind::Linux);
    let mut x = window(h.tab);
    let flat = frame(Pose::FLAT);
    for point in [(14., 14.), (500., 14.), (2., 90.), (-1., 120.)] {
        send(&mut x, flat, moved(point));
        send(&mut x, flat, button(ElementState::Pressed));
        send(&mut x, flat, moved((450., 200.)));
        send(&mut x, flat, button(ElementState::Released));
        assert_eq!(x.scene, Scene::default());
    }
    x.pointer.set_scale(2.);
    send(&mut x, flat, button(ElementState::Pressed));
    send(&mut x, flat, moved((530., 160.)));
    let mut expected = Scene::default();
    expected.input(Input::LeftDown((450., 200.)), Chord::Ctrl, false);
    expected.input(Input::Move((530., 160.)), Chord::Ctrl, false);
    assert_eq!(x.scene, expected);
    assert!(!x.motion.refresh);
    send(&mut x, flat, button(ElementState::Released));
    send(&mut x, flat, moved((600., 220.)));
    assert_eq!(x.scene.pose(), expected.pose());
    assert!(x.motion.refresh);
    let tab = x.surfaces.tabs.as_mut().unwrap();
    tab.poll_io(1000, false);
    assert_eq!(tab.state.with(|s| s.history_epoch), 0);
    assert!(h.sizes.try_recv().is_err());
}

#[test]
fn fractional_scene_wheel_neither_drains_program_notches_nor_refreshes_before_idle() {
    let mut x = window(Harness::new(Kind::Linux).tab);
    let flat = frame(Pose::FLAT);
    send(&mut x, flat, moved((400., 200.)));
    let pixel = |y| MouseScrollDelta::PixelDelta(PhysicalPosition::new(0., y));
    assert_eq!(x.wheel.rows(pixel(10.), 20), 0);
    x.tab_wheel_at(pixel(-10.), Some(flat), 0);
    assert_eq!(x.scene.pose().distance(), 1.0625);
    x.tab_wheel_at(MouseScrollDelta::LineDelta(9., -1.25), Some(flat), 90);
    assert_eq!(x.scene.pose().distance(), 1.21875);
    assert_eq!(x.wheel.rows(pixel(10.), 20), 1);
    assert!(!x.motion.tick(WHEEL_IDLE_MS));
    assert!(!x.motion.refresh);
    assert!(x.motion.tick(90 + WHEEL_IDLE_MS));
    assert!(x.motion.refresh && x.motion.wheel_idle.is_none());
    x.switch_root();
    for _ in 0..2 {
        assert!(x.scene_wheel(MouseScrollDelta::LineDelta(0., 100.), 20, false, 300));
        assert_eq!(x.scene.pose().distance(), xiu_core::scene::NEAREST);
    }
}

#[test]
fn reporting_ctrl_drag_and_wheel_use_the_presented_cell_and_keep_ctrl() {
    let h = Harness::new(Kind::Linux);
    let mut x = window(h.tab);
    x.surfaces.tabs.as_ref().unwrap().state.with(|s| {
        s.term.advance(b"\x1b[?1002h\x1b[?1006h");
    });
    // This turned frame remains visible while a reset awaits presentation.
    let mut displayed = Scene::default();
    for event in [
        Input::LeftDown((300., 200.)),
        Input::Move((450., 260.)),
        Input::Wheel(-3.),
    ] {
        displayed.input(event, Chord::Ctrl, false);
    }
    let shown = frame(displayed.pose());
    let project = |x, y| shown.0.project((x / 800., y / 512.)).unwrap();
    send(&mut x, shown, moved(project(163., 118.)));
    send(&mut x, shown, button(ElementState::Pressed));
    send(&mut x, shown, moved(project(233., 218.)));
    x.reset_scene_key();
    send(&mut x, shown, button(ElementState::Released));
    x.tab_wheel_at(MouseScrollDelta::LineDelta(1., -1.), Some(shown), 1);
    for expected in [
        "\x1b[<16;16;6M",
        "\x1b[<48;23;11M",
        "\x1b[<16;23;11m",
        "\x1b[<81;23;11M",
        "\x1b[<83;23;11M",
    ] {
        assert_eq!(recv(&h.writes), expected.as_bytes());
    }
    assert_eq!(x.scene, Scene::default());
}

#[test]
fn reporting_misses_and_unsupported_x10_wheels_never_fall_back_to_the_scene() {
    let h = Harness::new(Kind::Linux);
    let mut x = window(h.tab);
    let tab = x.surfaces.tabs.as_ref().unwrap().state.clone();
    tab.with(|s| s.term.advance(b"\x1b[?1002h\x1b[?1006h"));
    let mut far = Scene::default();
    far.input(Input::Wheel(-8.), Chord::Ctrl, false);
    let shown = frame(far.pose());
    send(&mut x, shown, moved((100., 100.)));
    send(&mut x, shown, button(ElementState::Pressed));
    send(&mut x, shown, moved((120., 130.)));
    send(&mut x, shown, button(ElementState::Released));
    let wheel = MouseScrollDelta::LineDelta(0., -1.);
    x.tab_wheel_at(wheel, Some(shown), 0);
    tab.with(|s| s.term.advance(b"\x1b[?9h"));
    send(&mut x, shown, moved((400., 256.)));
    x.tab_wheel_at(wheel, Some(shown), 1);
    x.surfaces.tabs.as_mut().unwrap().ime_commit("fence");
    assert_eq!(recv(&h.writes), b"fence");
    assert_eq!(x.scene, Scene::default());
}

#[test]
fn the_address_prompt_blocks_the_grid_until_dismissed() {
    let mut x = window(Harness::new(Kind::Linux).tab);
    let shown = frame(Pose::FLAT);
    send(&mut x, shown, moved((300., 180.)));
    assert!(x.hit(Some(shown)).is_some());
    x.ask_address();
    assert!(x.hit(Some(shown)).is_none());
    x.surfaces.address = None;
    assert!(x.hit(Some(shown)).is_some());
}

#[test]
fn text_that_lies_under_the_row_is_not_reached_through_it() {
    let mut x = window(Harness::new(Kind::Linux).tab);
    let shown = frame(Pose::FLAT);
    // Behind the last tab and the button for a new one, where the row has nothing to click.
    send(&mut x, shown, moved((700., 45.)));
    assert!(x.hit(Some(shown)).is_some());
    let (cell, at) = (shown.1.cell, controls::RowAt::Top);
    x.widget_pointer.bars = xiu_render::TabHits::new(SIZE, cell, 1., at, Default::default());
    assert_eq!(x.widget_pointer.bars.tab_hit(700., 45.), None);
    assert!(x.hit(Some(shown)).is_none());
    send(&mut x, shown, moved((700., 75.)));
    assert!(x.hit(Some(shown)).is_some());
}

#[test]
fn changing_mouse_owner_or_losing_capture_does_not_resume_a_stale_turn() {
    let mut x = window(Harness::new(Kind::Linux).tab);
    let flat = frame(Pose::FLAT);
    for edge in ["report", "ctrl", "focus", "leave", "tab", "menu"] {
        send(&mut x, flat, moved((300., 180.)));
        send(&mut x, flat, button(ElementState::Pressed));
        assert!(x.motion.drag.is_some());
        match edge {
            "report" => {
                let tab = x.surfaces.tabs.as_ref().unwrap().state.clone();
                tab.with(|s| s.term.advance(b"\x1b[?1002h"));
                send(&mut x, flat, moved((500., 300.)));
                tab.with(|s| s.term.advance(b"\x1b[?1002l"));
            }
            "ctrl" => x.set_modifiers(ModifiersState::empty()),
            "focus" => {
                x.focus_lost();
                x.focused = true;
            }
            "leave" => send(
                &mut x,
                flat,
                WindowEvent::CursorLeft {
                    device_id: DeviceId::dummy(),
                },
            ),
            "tab" => {
                x.switch_root();
                x.switch_root();
                assert!(x.presented_tab.is_none());
                finish(&mut x, FrameOutcome::Presented);
            }
            _ => {
                x.open_menu();
                x.answer_widget(1, MenuOutcome::Back);
            }
        }
        x.set_modifiers(CTRL);
        send(&mut x, flat, moved((510., 300.)));
        assert_eq!(x.scene, Scene::default(), "{edge}");
        assert!(x.motion.drag.is_none(), "{edge}");
    }
}

#[test]
fn font_reflow_invalidates_drag_and_resizes_hidden_ptys_before_new_hits() {
    let first = Harness::new(Kind::Linux);
    let mut x = window(first.tab);
    x.select_id(ROOT);
    let second = Harness::numbered(x.surfaces.tabs.push("shell://", "Shell"), Kind::Conpty);
    x.surfaces.attach(second.tab);
    x.select_id(2);
    finish(&mut x, FrameOutcome::Presented);
    let old = frame(Pose::FLAT);
    send(&mut x, old, moved((165., 121.)));
    assert_eq!(x.hit(Some(old)), Some((5, 15)));
    send(&mut x, old, button(ElementState::Pressed));
    assert!(x.motion.drag.is_some());

    x.surfaces.zoom(xiu_core::grid::FontKey::Larger);
    let console = x.surfaces.console().unwrap();
    let cell = console.cell(1., 11.);
    let margins = TermExtras::margins(console.margins(1.), cell, SIZE.0, true);
    let size = io::grid_size(SIZE, cell, margins);
    x.reflow(Some(io::GridSize { size, cell }));
    assert!(x.motion.drag.is_none() && x.motion.refresh);
    for slot in &x.surfaces.tabs.order {
        slot.pty.as_ref().unwrap().state.with(|s| {
            assert_eq!(
                (s.term.cols(), s.term.rows()),
                (size.cols.into(), size.rows.into())
            );
            assert_eq!(s.history_epoch, 1);
            s.term.advance(b"\x1b[16t");
            assert_eq!(s.term.take_replies(), b"\x1b[6;22;11t");
        });
    }
    let new = (
        old.0,
        Grid {
            cell,
            margins,
            cols: size.cols.into(),
            rows: size.rows.into(),
        },
    );
    finish(&mut x, FrameOutcome::Missed(Retry::Now));
    assert!(x.motion.refresh);
    assert_eq!(x.hit(Some(old)), None);
    assert_eq!(x.hit(Some(new)), None);
    x.poll_tabs(u64::MAX, &mut false, &mut None);
    assert_eq!(recv(&first.sizes), size);
    assert_eq!(recv(&second.sizes), size);
    finish(&mut x, FrameOutcome::Presented);
    assert_eq!(x.hit(Some(new)), Some((3, 1)));
    assert!(!x.motion.refresh);
}

#[test]
fn keyboard_reset_clears_pending_motion_and_keeps_release_out_of_the_program() {
    let mut x = window(Harness::new(Kind::Linux).tab);
    let flat = frame(Pose::FLAT);
    send(&mut x, flat, moved((300., 180.)));
    send(&mut x, flat, button(ElementState::Pressed));
    x.tab_wheel_at(MouseScrollDelta::LineDelta(0., -1.), Some(flat), 1);
    let mut key = stroke("Digit0", ")");
    key.mods = CTRL | ModifiersState::SHIFT;
    assert_eq!(x.route_stroke(&key, false, false), TabKey::ResetScene);
    x.reset_scene_key();
    assert_eq!(x.scene, Scene::default());
    assert!(x.motion.refresh && x.motion.drag.is_none() && x.motion.wheel_idle.is_none());
    key.pressed = false;
    key.mods = ModifiersState::empty();
    assert_eq!(x.route_stroke(&key, false, false), TabKey::Consumed);
    x.open_menu();
    key.pressed = true;
    key.mods = CTRL | ModifiersState::SHIFT;
    assert_eq!(x.route_stroke(&key, false, false), TabKey::Widget);
}

fn named_button(button: MouseButton, state: ElementState) -> WindowEvent {
    WindowEvent::MouseInput {
        device_id: DeviceId::dummy(),
        button,
        state,
    }
}

fn press_at(x: &mut Xiu<()>, shown: (Camera, Grid), p: Point, button: MouseButton) {
    send(x, shown, moved(p));
    send(x, shown, named_button(button, ElementState::Pressed));
    send(x, shown, named_button(button, ElementState::Released));
}

fn choose(x: &mut Xiu<()>, id: &str) {
    pick(x, id);
    assert!(x.surfaces.menu.is_none());
}

/// Click a row of the menu. A question can follow it.
fn pick(x: &mut Xiu<()>, id: &str) {
    let menu = x.surfaces.menu.as_ref().expect("context menu");
    let index = menu.items.iter().position(|item| item.id == id).unwrap();
    let (left, top) = menu.at.unwrap();
    let layout = menu::layout(
        menu,
        SIZE,
        frame(Pose::FLAT).1.cell,
        1.,
        menu::Anchor::Below { x: left, y: top },
        |c| xiu_term::width::Widths::default().width(c),
    );
    let row = layout.rows[index - layout.first_item];
    x.widget_pointer.presented(&x.surfaces, Some(layout));
    x.widget_pointer.point = Some((row.x as f64 + 2., row.y as f64 + 2.));
    let mut edge = |state| {
        x.widget_pointer
            .event(&mut x.surfaces, x.pointer.layout(), &button(state))
            .unwrap()
    };
    assert_eq!(edge(ElementState::Pressed), MenuOutcome::Stay);
    let outcome = edge(ElementState::Released);
    assert!(matches!(outcome, MenuOutcome::Activate(_)), "{id}");
    x.answer_widget(3, outcome);
}

#[test]
fn right_menu_uses_the_presented_panel_and_real_copy_paste_find_and_clear() {
    let h = Harness::new(Kind::Linux);
    let mut x = window(h.tab);
    x.set_modifiers(ModifiersState::empty());
    let shown = turned();
    let at = cell(shown, 0, 1);
    let state = x.surfaces.tabs.as_ref().unwrap().state.clone();
    state.with(|s| {
        s.term.resize(8, 2);
        s.term.advance("past\r\n語\r\nlive".as_bytes());
        s.scroll.anchor = Some(s.term.first_line());
    });
    x.clipboard.writes = Some(vec![]);
    x.clipboard.primary = Some("old".into());
    let right = |x: &mut Xiu<()>| press_at(x, shown, at, MouseButton::Right);
    press_at(&mut x, shown, (14., 14.), MouseButton::Right);
    assert!(x.surfaces.menu.is_none());
    x.presented_tab = None;
    right(&mut x);
    assert!(x.surfaces.menu.is_none());
    finish(&mut x, FrameOutcome::Presented);
    right(&mut x);
    assert_eq!(
        x.surfaces.widget().unwrap().at,
        Some((at.0 as u32, at.1 as u32))
    );
    assert_eq!(x.surfaces.owner(), Some(Owner::Menu));
    choose(&mut x, "xiu.select.all");
    assert_eq!(x.clipboard.primary.as_deref(), Some("past\n語\nlive"));
    assert!(x.clipboard.text().is_none());
    right(&mut x);
    choose(&mut x, "xiu.copy");
    // The clipboard copy takes the host's line endings; PRIMARY stays LF.
    let primary = x.clipboard.primary.clone().unwrap();
    let expected = crate::window::copy::line_endings(&primary, cfg!(windows));
    assert_eq!(x.clipboard.text(), Some(expected));
    right(&mut x);
    choose(&mut x, "xiu.paste");
    assert_eq!(x.surfaces.owner(), Some(Owner::Tab));
    assert!(h.writes.try_recv().is_err());
    x.answer_widget(4, MenuOutcome::Activate(menu::Action::Cancel));
    right(&mut x);
    choose(&mut x, "xiu.find");
    assert!(x.surfaces.find.is_some());
    right(&mut x);
    choose(&mut x, "xiu.clear");
    assert!(x.surfaces.find.is_none());
    state.with(|s| {
        assert!(s.term.selection().is_none() && s.scroll.anchor.is_none());
        assert!(s.term.scrollback().is_empty());
        assert_eq!(s.term.screen_lines(), ["", ""]);
        assert_eq!(s.history_epoch, 1);
    });
    assert!(h.writes.try_recv().is_err());
}

#[test]
fn right_and_middle_report_before_local_actions_unless_shift_takes_them() {
    let h = Harness::new(Kind::Linux);
    let mut x = window(h.tab);
    x.set_modifiers(ModifiersState::empty());
    let shell = x.shell.as_mut().unwrap();
    shell.set_right_click(controls::RightClick::Program);
    x.clipboard.primary = Some("primary".into());
    x.clipboard.writes = Some(vec!["regular".into()]);
    let shown = turned();
    let at = cell(shown, 2, 4);
    x.surfaces
        .tabs
        .as_ref()
        .unwrap()
        .state
        .with(|s| s.term.advance(b"\x1b[?1000h\x1b[?1006h"));
    finish(&mut x, FrameOutcome::Presented);
    for (button, code) in [(MouseButton::Right, 2), (MouseButton::Middle, 1)] {
        press_at(&mut x, shown, at, button);
        assert!(x.surfaces.widget().is_none());
        for suffix in ["M", "m"] {
            assert_eq!(
                recv(&h.writes),
                format!("\x1b[<{code};5;3{suffix}").as_bytes()
            );
        }
    }
    x.set_modifiers(ModifiersState::SHIFT);
    press_at(&mut x, shown, at, MouseButton::Right);
    assert_eq!(x.surfaces.owner(), Some(Owner::Menu));
    x.answer_widget(1, MenuOutcome::Back);
    press_at(&mut x, shown, at, MouseButton::Middle);
    assert_eq!(recv(&h.writes), b"primary");
    x.clipboard.primary = Some("first\nsecond".into());
    press_at(&mut x, shown, at, MouseButton::Middle);
    assert_eq!(x.surfaces.owner(), Some(Owner::Tab));
    x.answer_widget(2, MenuOutcome::Activate(menu::Action::Cancel));
    x.clipboard.primary = None;
    press_at(&mut x, shown, at, MouseButton::Middle);
    x.surfaces.tabs.as_mut().unwrap().ime_commit("fence");
    assert_eq!(recv(&h.writes), b"fence", "no fallback to CLIPBOARD");
}

#[test]
fn a_right_click_opens_the_menu_over_a_program_that_takes_the_mouse_and_shift_gives_it_away() {
    // Clicks alone, with drags, and every motion, in cells and in pixels.
    for modes in ["1000;1006", "1002;1006", "1003;1006", "1002;1016"] {
        let h = Harness::new(Kind::Linux);
        let mut x = window(h.tab);
        x.set_modifiers(ModifiersState::empty());
        let shown = frame(Pose::FLAT);
        let at = cell(shown, 2, 4);
        let state = x.surfaces.tabs.as_ref().unwrap().state.clone();
        state.with(|s| {
            let link = "\x1b[3;1H\x1b]8;;https://h.test/a\x07some words\x1b]8;;\x07";
            s.term.advance(link.as_bytes());
            s.term.advance(format!("\x1b[?{modes}h").as_bytes());
        });
        finish(&mut x, FrameOutcome::Presented);
        send(&mut x, shown, moved(at));
        if modes.starts_with("1003") {
            assert!(recv(&h.writes).starts_with(b"\x1b[<35;"));
        }
        let fence = |x: &mut Xiu<()>| {
            x.surfaces.tabs.as_mut().unwrap().ime_commit("fence");
            assert_eq!(recv(&h.writes), b"fence", "{modes}: nothing before it");
        };
        let right = |state| named_button(MouseButton::Right, state);
        send(&mut x, shown, right(ElementState::Pressed));
        assert_eq!(x.surfaces.owner(), Some(Owner::Menu), "{modes}");
        let menu = x.surfaces.widget().unwrap();
        assert_eq!(menu.at, Some((at.0 as u32, at.1 as u32)));
        // The link under the mouse is offered here too.
        assert!(menu.items.iter().any(|i| i.id == "xiu.open"), "{modes}");
        send(&mut x, shown, right(ElementState::Released));
        x.answer_widget(1, MenuOutcome::Back);
        // Closed between the press and the release, the release is nobody's either.
        send(&mut x, shown, right(ElementState::Pressed));
        x.answer_widget(1, MenuOutcome::Back);
        send(&mut x, shown, right(ElementState::Released));
        fence(&mut x);
        // With Shift the program has all of it, also when Shift is let go first, as a plain click.
        for early in [false, true] {
            x.set_modifiers(ModifiersState::SHIFT);
            send(&mut x, shown, right(ElementState::Pressed));
            assert!(x.surfaces.owner().is_none(), "{modes}");
            if early {
                x.set_modifiers(ModifiersState::empty());
            }
            send(&mut x, shown, right(ElementState::Released));
            for end in ["M", "m"] {
                let told = String::from_utf8(recv(&h.writes)).unwrap();
                assert!(told.starts_with("\x1b[<2;"), "{modes}: {told:?}");
                assert!(told.ends_with(end), "{modes}: {told:?}");
            }
            assert!(x.surfaces.owner().is_none(), "{modes}");
        }
        // The same button is let go when something ends the press.
        x.set_modifiers(ModifiersState::SHIFT);
        send(&mut x, shown, right(ElementState::Pressed));
        x.cancel_pointer();
        for _ in 0..2 {
            assert!(recv(&h.writes).starts_with(b"\x1b[<2;"), "{modes}");
        }
        send(&mut x, shown, right(ElementState::Released));
        x.set_modifiers(ModifiersState::empty());
        // While the program holds the left button, a right one is neither its nor a menu.
        send(&mut x, shown, button(ElementState::Pressed));
        assert!(recv(&h.writes).starts_with(b"\x1b[<0;"));
        send(&mut x, shown, right(ElementState::Pressed));
        send(&mut x, shown, right(ElementState::Released));
        assert!(x.surfaces.owner().is_none(), "{modes}");
        fence(&mut x);
        send(&mut x, shown, button(ElementState::Released));
        assert!(recv(&h.writes).starts_with(b"\x1b[<0;"));
        // The other buttons are the program's as before.
        send(
            &mut x,
            shown,
            named_button(MouseButton::Middle, ElementState::Pressed),
        );
        assert!(recv(&h.writes).starts_with(b"\x1b[<1;"));
    }
}

#[test]
fn whose_a_right_click_is_is_kept_once_somebody_chose() {
    use controls::RightClick::{Menu, Program};
    let mut x = window(Harness::new(Kind::Linux).tab);
    x.sync_surfaces();
    assert_eq!(x.store.load_right_click().unwrap(), None);
    for to in [Program, Menu] {
        x.shell.as_mut().unwrap().choose_right_click(to);
        x.sync_surfaces();
        assert_eq!(x.store.load_right_click().unwrap(), Some(to));
    }
}

#[test]
fn the_menu_of_the_text_leads_to_the_menu_of_the_window_which_root_has_at_once() {
    let mut x = window(Harness::new(Kind::Linux).tab);
    x.set_modifiers(ModifiersState::empty());
    let shown = frame(Pose::FLAT);
    let at = cell(shown, 2, 4);
    for id in ["xiu.sessions", "xiu.root", "xiu.help", "xiu.sessions.new"] {
        press_at(&mut x, shown, at, MouseButton::Right);
        let menu = x.surfaces.widget_mut().unwrap();
        let last = menu.items.len() - 1;
        assert_eq!(menu::activate(menu, last), MenuOutcome::Stay);
        let menu = x.surfaces.widget_mut().unwrap();
        let row = menu.items.iter().position(|i| i.id == id).unwrap();
        let outcome = menu::activate(menu, row);
        let choice = x.window_choice(outcome);
        match id {
            "xiu.sessions" => {
                assert_eq!(choice, None);
                x.answer_widget(1, outcome);
                assert!(x.keyboard.page.in_preferences());
                x.keyboard.dismiss();
                x.sync_surfaces();
            }
            "xiu.root" => assert_eq!(choice, Some(menu::Action::Root)),
            "xiu.help" => {
                assert_eq!(choice, Some(menu::Action::Help));
                assert_eq!(x.surfaces.widget().unwrap().depth(), 2);
                x.surfaces.menu = None;
            }
            _ => assert_eq!(choice, Some(menu::Action::NewTab)),
        }
        assert!(x.surfaces.owner().is_none(), "{id}");
    }
    x.switch_root();
    finish(&mut x, FrameOutcome::Presented);
    press_at(&mut x, shown, at, MouseButton::Right);
    assert_eq!(x.surfaces.widget(), Some(&x.window_menu()));
}

#[test]
fn completed_drag_publishes_primary_once_and_plain_click_preserves_it() {
    // The in-memory owner below avoids a real display. Pin the two native
    // arboard selections as well, on both build hosts.
    let native: String = include_str!("../copy.rs").split_whitespace().collect();
    for method in ["get", "set"] {
        assert!(native.contains(&format!(
            ".{method}().clipboard(LinuxClipboardKind::Primary).text("
        )));
    }
    let mut x = window(Harness::new(Kind::Linux).tab);
    x.set_modifiers(ModifiersState::empty());
    x.clipboard.primary = Some("old".into());
    x.surfaces
        .tabs
        .as_ref()
        .unwrap()
        .state
        .with(|s| s.term.advance("e\u{301}界".as_bytes()));
    let shown = turned();
    send(&mut x, shown, moved(cell(shown, 0, 0)));
    send(&mut x, shown, button(ElementState::Pressed));
    send(&mut x, shown, moved(cell(shown, 0, 2)));
    assert_eq!(x.clipboard.primary.as_deref(), Some("old"));
    send(&mut x, shown, button(ElementState::Released));
    assert_eq!(x.clipboard.primary.as_deref(), Some("e\u{301}界"));
    click(&mut x, shown, cell(shown, 1, 1), 100);
    assert_eq!(x.clipboard.primary.as_deref(), Some("e\u{301}界"));
}

#[test]
fn osc8_click_continues_across_a_row_boundary_only_for_the_same_id_and_uri() {
    for bytewise in [false, true] {
        for (id, uri, opens) in [
            ("a", "https://h.test/a", true),
            ("b", "https://h.test/a", false),
            ("a", "https://h.test/b", false),
        ] {
            let mut x = window(Harness::new(Kind::Linux).tab);
            let flat = frame(Pose::FLAT);
            let input = format!(
                "\x1b[3;3H\x1b]8;id=a;https://h.test/a\x07x\x1b]8;;\x07\x1b[4;3H\x1b]8;id={id};{uri}\x07y"
            );
            x.surfaces.tabs.as_ref().unwrap().state.with(|s| {
                s.term = xiu_term::Term::new(xiu_term::Config {
                    cols: 8,
                    rows: 4,
                    ..Default::default()
                });
                if bytewise {
                    for byte in input.as_bytes() {
                        s.term.advance(std::slice::from_ref(byte));
                    }
                } else {
                    s.term.advance(input.as_bytes());
                }
            });
            finish(&mut x, FrameOutcome::Presented);
            let (x0, y0) = cell(flat, 2, 2);
            send(&mut x, flat, moved((x0, y0 + 9.9)));
            send(&mut x, flat, button(ElementState::Pressed));
            send(&mut x, flat, moved((x0, y0 + 10.1)));
            send(&mut x, flat, button(ElementState::Released));
            assert_eq!(!x.viewer_actions.is_empty(), opens, "{id} {uri}");
        }
    }
}

#[test]
fn ctrl_release_over_the_same_history_link_opens_but_drag_or_replacement_does_not() {
    use xiu_term::ViewerAction;
    let mut x = window(Harness::new(Kind::Linux).tab);
    let shown = turned();
    let at = cell(shown, 0, 1);
    let state = x.surfaces.tabs.as_ref().unwrap().state.clone();
    let link = "\x1b]8;;https://bücher.test\x07界\x1b]8;;\x07";
    state.with(|s| {
        s.term.advance(link.as_bytes());
        s.term.advance(&b"\r\n".repeat(s.term.rows()));
        s.scroll.anchor = Some(0);
    });
    finish(&mut x, FrameOutcome::Presented);
    send(&mut x, shown, moved(at));
    assert_eq!(
        x.motion.hover.as_deref(),
        Some("https://xn--bcher-kva.test/")
    );
    send(&mut x, shown, button(ElementState::Pressed));
    assert!(x.viewer_actions.is_empty());
    send(&mut x, shown, moved((at.0 + 0.1, at.1)));
    send(&mut x, shown, button(ElementState::Released));
    assert_eq!(
        x.viewer_actions,
        [ViewerAction::Open("https://bücher.test".into())]
    );
    assert_eq!(x.scene.pose(), Pose::FLAT);
    send(&mut x, shown, button(ElementState::Pressed));
    send(&mut x, shown, moved(cell(shown, 2, 6)));
    assert_ne!(x.scene.pose(), Pose::FLAT);
    send(&mut x, shown, moved(at));
    send(&mut x, shown, button(ElementState::Released));
    assert_eq!(
        x.viewer_actions.len(),
        1,
        "returning after a drag is not a click"
    );
    state.with(|s| {
        s.scroll.anchor = None;
        s.term.advance(b"\x1b[H");
        s.term.advance(link.as_bytes());
    });
    finish(&mut x, FrameOutcome::Presented);
    send(&mut x, shown, button(ElementState::Pressed));
    state.with(|s| {
        s.term
            .advance(b"\x1b[H\x1b]8;;https://changed.test\x07xx\x1b]8;;\x07")
    });
    send(&mut x, shown, button(ElementState::Released));
    click(&mut x, shown, at, 3);
    assert_eq!(x.viewer_actions.len(), 1, "never open unseen output");
    finish(&mut x, FrameOutcome::Presented);
    press_at(&mut x, shown, at, MouseButton::Right);
    choose(&mut x, "xiu.open");
    assert_eq!(
        x.viewer_actions.last(),
        Some(&ViewerAction::Open("https://changed.test".into()))
    );
}

#[test]
fn a_click_the_menu_and_the_mark_ask_before_a_link_that_shows_another_site() {
    use xiu_term::ViewerAction;
    let mut x = window(Harness::new(Kind::Linux).tab);
    let shown = turned();
    let at = cell(shown, 0, 3);
    let state = x.surfaces.tabs.as_ref().unwrap().state.clone();
    state.with(|s| {
        s.term
            .advance(b"\x1b]8;;https://evil.test/x\x07https://bank.test\x1b]8;;\x07\x1b[H")
    });
    finish(&mut x, FrameOutcome::Presented);
    let evil = [ViewerAction::Open("https://evil.test/x".into())];
    let asks = |x: &mut Xiu<()>| {
        let menu = x.surfaces.menu.as_ref().expect("a question");
        assert!(menu.title_lines[0].contains("bank.test") && x.viewer_actions.is_empty());
    };
    // Hovering tells the real address.
    send(&mut x, shown, moved(at));
    assert_eq!(x.motion.hover.as_deref(), Some("https://evil.test/x"));
    click(&mut x, shown, at, 3);
    asks(&mut x);
    choose(&mut x, "xiu.q.link.cancel");
    assert!(x.viewer_actions.is_empty() && x.surfaces.menu.is_none());
    click(&mut x, shown, at, 5);
    asks(&mut x);
    choose(&mut x, "xiu.q.link.open");
    assert_eq!(std::mem::take(&mut x.viewer_actions), evil);

    finish(&mut x, FrameOutcome::Presented);
    press_at(&mut x, shown, at, MouseButton::Right);
    pick(&mut x, "xiu.open");
    asks(&mut x);
    choose(&mut x, "xiu.q.link.open");
    assert_eq!(std::mem::take(&mut x.viewer_actions), evil);

    x.start_mark();
    x.key_menu(0);
    pick(&mut x, "xiu.open");
    asks(&mut x);
    choose(&mut x, "xiu.q.link.cancel");
    assert!(x.viewer_actions.is_empty());
}

#[test]
fn menu_reveal_retains_the_pressed_target_and_switches_are_explicit() {
    let mut x = window(Harness::new(Kind::Linux).tab);
    let shown = turned();
    let at = cell(shown, 0, 0);
    let state = x.surfaces.tabs.as_ref().unwrap().state.clone();
    state.with(|s| {
        s.term
            .advance(b"\x1b]8;;file:///C:/tmp/a%20b.exe\x07x\x1b]8;;\x07")
    });
    finish(&mut x, FrameOutcome::Presented);
    press_at(&mut x, shown, at, MouseButton::Right);
    assert!(x.viewer_actions.is_empty());
    state.with(|s| {
        s.term
            .advance(b"\r\x1b]8;;https://changed.test\x07x\x1b]8;;\x07")
    });
    choose(&mut x, "xiu.reveal");
    assert_eq!(
        x.viewer_actions,
        [xiu_term::ViewerAction::Reveal("/C:/tmp/a b.exe".into())]
    );
    assert!(!x.surfaces.tabs.as_ref().unwrap().osc52());
    assert_eq!(x.surfaces.times, None);
    for on in [true, false] {
        finish(&mut x, FrameOutcome::Presented);
        press_at(&mut x, shown, at, MouseButton::Right);
        choose(&mut x, "xiu.osc52");
        assert_eq!(x.surfaces.tabs.as_ref().unwrap().osc52(), on);
        press_at(&mut x, shown, at, MouseButton::Right);
        choose(&mut x, "xiu.times");
        assert_eq!(x.surfaces.times.is_some(), on);
        assert!(x.presented_tab.is_none());
    }
}

fn click(x: &mut Xiu<()>, shown: (Camera, Grid), point: Point, now: u64) {
    send_at(x, shown, moved(point), now);
    send_at(x, shown, button(ElementState::Pressed), now);
    send_at(x, shown, button(ElementState::Released), now + 1);
}

fn turned() -> (Camera, Grid) {
    let mut scene = Scene::default();
    for event in [
        Input::LeftDown((300., 200.)),
        Input::Move((450., 260.)),
        Input::Wheel(-4.),
    ] {
        scene.input(event, Chord::Ctrl, false);
    }
    frame(scene.pose())
}

fn cell(shown: (Camera, Grid), row: usize, col: usize) -> Point {
    let (camera, grid) = shown;
    let (x, y) = cell_origin(row, col, grid.cell, grid.margins);
    camera
        .project(((f64::from(x) + 5.) / 800., (f64::from(y) + 10.) / 512.))
        .unwrap()
}

#[test]
fn character_word_and_logical_line_use_the_displayed_history_and_os_click_limits() {
    let h = Harness::new(Kind::Linux);
    let mut x = window(h.tab);
    x.pointer = Pointer::new(Layout::default(), controls::DoubleClick::from_os(150, 4, 4));
    x.pointer.set_size(SIZE);
    x.set_modifiers(ModifiersState::empty());
    let tab = x.surfaces.tabs.as_ref().unwrap().state.clone();
    let mut shown = turned();
    shown.1.cols = 8;
    shown.1.rows = 3;
    tab.with(|s| {
        s.term = xiu_term::Term::new(xiu_term::Config {
            cols: 8,
            rows: 3,
            ..Default::default()
        });
        s.term
            .advance("\x1b[?2027hskip\r\nab c👩‍💻def ghi\r\nmore\r\nlast".as_bytes());
        s.scroll.anchor = Some(1);
    });
    finish(&mut x, FrameOutcome::Presented);
    let start = cell(shown, 0, 5); // continuation of the ZWJ cluster
    let end = cell(shown, 1, 0);
    let text = || tab.with(|s| s.term.selection_text());
    // Another read and a scroll to the bottom have not yet reached the screen.
    tab.with(|s| {
        s.scroll.anchor = None;
        s.term.advance(b"\r\nnext");
    });
    finish(&mut x, FrameOutcome::Missed(Retry::Now));
    send(&mut x, shown, moved(start));
    send(&mut x, shown, button(ElementState::Pressed));
    send(&mut x, shown, moved(end));
    send(&mut x, shown, button(ElementState::Released));
    assert_eq!(text().as_deref(), Some("👩‍💻def"));
    click(&mut x, shown, start, 1);
    assert_eq!(text(), None, "an ordinary click clears the drag");
    click(&mut x, shown, start, 152);
    assert_eq!(text(), None, "outside the native interval");
    click(&mut x, shown, start, 302);
    assert_eq!(text().as_deref(), Some("c👩‍💻def"));
    click(&mut x, shown, start, 420);
    assert_eq!(text().as_deref(), Some("ab c👩‍💻def ghi"));
    click(&mut x, shown, start, 450);
    assert_eq!(text(), None);
    tab.with(|s| s.history_epoch += 1);
    click(&mut x, shown, start, 460);
    assert_eq!(text(), None, "do not resolve a reused absolute row");
}

#[test]
fn shift_takes_the_mouse_for_a_block_extension_and_local_wheel() {
    let h = Harness::new(Kind::Linux);
    let mut x = window(h.tab);
    let shown = frame(Pose::FLAT);
    let tab = x.surfaces.tabs.as_ref().unwrap().state.clone();
    tab.with(|s| {
        s.term.advance(&b"b\r\n".repeat(28));
        s.term
            .advance(b"\x1b[3;1Habcde\x1b[4;1Hfghij\x1b[5;1Hklmno\x1b[?1003;1006h");
    });
    finish(&mut x, FrameOutcome::Presented);
    x.set_modifiers(ModifiersState::ALT | ModifiersState::SHIFT);
    send(&mut x, shown, moved(cell(shown, 2, 1)));
    send(&mut x, shown, button(ElementState::Pressed));
    x.set_modifiers(ModifiersState::empty()); // the drag still owns its release
    send(&mut x, shown, moved(cell(shown, 3, 3)));
    send(&mut x, shown, button(ElementState::Released));
    assert_eq!(
        tab.with(|s| s.term.selection_text()).as_deref(),
        Some("bcd\nghi")
    );
    x.set_modifiers(ModifiersState::SHIFT);
    click(&mut x, shown, cell(shown, 4, 2), 300);
    assert_eq!(
        tab.with(|s| s.term.selection_text()).as_deref(),
        Some("bc\ngh\nlm")
    );
    let wheel = MouseScrollDelta::LineDelta(0., 1.);
    x.tab_wheel_at(wheel, Some(shown), 400);
    assert!(tab.with(|s| s.scroll.anchor.is_some()));
    tab.with(|s| s.term.advance(b"\x1b[?1049h"));
    x.tab_wheel_at(wheel, Some(shown), 500);
    x.surfaces.tabs.as_mut().unwrap().ime_commit("fence");
    assert_eq!(recv(&h.writes), b"fence");
}

#[test]
fn x10_then_normal_then_button_then_any_motion_reach_only_the_requested_reports() {
    use ElementState::*;
    use MouseButton::*;
    let h = Harness::new(Kind::Linux);
    let mut x = window(h.tab);
    x.set_modifiers(ModifiersState::empty());
    let shell = x.shell.as_mut().unwrap();
    shell.set_right_click(controls::RightClick::Program);
    let shown = turned();
    let tab = x.surfaces.tabs.as_ref().unwrap().state.clone();
    tab.with(|s| s.term.advance(b"\x1b[?9h"));
    send(&mut x, shown, moved(cell(shown, 5, 15)));
    send(&mut x, shown, named_button(Right, Pressed));
    send(&mut x, shown, moved(cell(shown, 7, 20)));
    send(&mut x, shown, named_button(Right, Released));
    tab.with(|s| s.term.advance(b"\x1b[?1000h"));
    x.set_modifiers(ModifiersState::ALT);
    send(&mut x, shown, named_button(Middle, Pressed));
    send(&mut x, shown, moved(cell(shown, 6, 21)));
    send(&mut x, shown, named_button(Middle, Released));
    tab.with(|s| s.term.advance(b"\x1b[?1002;1006h"));
    x.set_modifiers(ModifiersState::empty());
    send(&mut x, shown, moved(cell(shown, 2, 2)));
    send(&mut x, shown, named_button(Left, Pressed));
    send(&mut x, shown, named_button(Right, Pressed));
    send(&mut x, shown, moved(cell(shown, 9, 10)));
    send(&mut x, shown, named_button(Right, Released));
    send(&mut x, shown, moved(cell(shown, 9, 11)));
    send(&mut x, shown, named_button(Left, Released));
    tab.with(|s| s.term.advance(b"\x1b[?1003h"));
    let p = cell(shown, 10, 26);
    send(&mut x, shown, moved(p));
    send(&mut x, shown, moved((p.0 + 0.1, p.1)));
    send(&mut x, shown, named_button(Back, Pressed));
    send(&mut x, shown, named_button(Back, Released));
    x.surfaces.tabs.as_mut().unwrap().ime_commit("fence");
    for expected in [
        b"\x1b[M\"0&".as_slice(),
        b"\x1b[M)5(",
        b"\x1b[M+6'",
        b"\x1b[<0;3;3M",
        b"\x1b[<2;3;3M",
        b"\x1b[<34;11;10M",
        b"\x1b[<2;11;10m",
        b"\x1b[<32;12;10M",
        b"\x1b[<0;12;10m",
        b"\x1b[<35;27;11M",
        b"fence",
    ] {
        assert_eq!(recv(&h.writes), expected);
    }
    assert!(tab.with(|s| s.term.selection().is_none()));
}

#[test]
fn sgr_pixels_use_the_original_text_area_on_press_motion_release_and_both_wheels() {
    let h = Harness::new(Kind::Linux);
    let mut x = window(h.tab);
    x.set_modifiers(ModifiersState::empty());
    let shown = turned();
    let modes = InputModes {
        mouse: MouseMode::Button,
        pixel_mouse: true,
        ..Default::default()
    };
    let project = |x: f64| shown.0.project((x / 800., 320.5 / 512.)).unwrap();
    for (pos, event) in [
        (469.5, button(ElementState::Pressed)),
        (470.5, moved(project(470.5))),
        (471.5, button(ElementState::Released)),
    ] {
        x.widget_pointer.point = Some(project(pos));
        x.route_pointer(&event, Some(shown), 0, modes);
    }
    x.route_wheel(MouseScrollDelta::LineDelta(-1., 1.), Some(shown), 1, modes);
    for expected in [0, 32, 0, 64, 66]
        .into_iter()
        .zip([462, 463, 464, 464, 464])
        .zip(['M', 'M', 'm', 'M', 'M'])
    {
        let ((code, x), end) = expected;
        assert_eq!(
            recv(&h.writes),
            format!("\x1b[<{code};{x};313{end}").as_bytes()
        );
    }
}

#[test]
fn link_text_program_and_chrome_hover_follow_the_turned_history() {
    let h = Harness::new(Kind::Linux);
    let mut x = window(h.tab);
    x.set_modifiers(ModifiersState::empty());
    let tab = x.surfaces.tabs.as_ref().unwrap().state.clone();
    let shown = turned();
    tab.with(|s| {
        s.term
            .advance("a\x1b]8;;https://example.org\x07界\x1b]8;;\x07z".as_bytes());
        s.term.advance(&b"\r\n".repeat(s.term.rows()));
        s.scroll.anchor = Some(0);
    });
    finish(&mut x, FrameOutcome::Presented);
    let icon = |x: &mut Xiu<()>, point: Point| {
        send(x, shown, moved(point));
        x.pointer_icon(Some(shown))
    };
    assert_eq!(icon(&mut x, cell(shown, 0, 3)), CursorIcon::Text);
    let link = cell(shown, 0, 2);
    assert_eq!(icon(&mut x, link), CursorIcon::Pointer);
    assert_eq!(icon(&mut x, (14., 14.)), CursorIcon::Default);
    assert_eq!(icon(&mut x, (60., 180.)), CursorIcon::Default);
    tab.with(|s| s.term.advance(b"\x1b[?1000h"));
    assert_eq!(icon(&mut x, link), CursorIcon::Default);
    x.set_modifiers(ModifiersState::SHIFT);
    assert_eq!(x.pointer_icon(Some(shown)), CursorIcon::Pointer);
    x.open_menu();
    assert_eq!(icon(&mut x, link), CursorIcon::Default);
    assert!(h.writes.try_recv().is_err());
}

#[test]
fn a_missed_press_cannot_capture_and_a_turned_drag_uses_the_projected_edge() {
    let h = Harness::new(Kind::Linux);
    let mut x = window(h.tab);
    let tab = x.surfaces.tabs.as_ref().unwrap().state.clone();
    tab.with(|s| {
        s.term.advance(&b"abcde\r\n".repeat(40));
    });
    finish(&mut x, FrameOutcome::Presented);
    let shown = turned();
    let inside = cell(shown, 3, 2);
    let miss = (65., 170.);
    assert!(shown.0.cell_at(miss, shown.1).is_none());
    let wheel = MouseScrollDelta::LineDelta(0., 1.);
    for mods in [CTRL, ModifiersState::empty()] {
        x.set_modifiers(mods);
        send(&mut x, shown, moved(miss));
        x.tab_wheel_at(wheel, Some(shown), 1);
        send(&mut x, shown, button(ElementState::Pressed));
        send(&mut x, shown, moved(inside));
        send(&mut x, shown, button(ElementState::Released));
        assert_eq!(x.scene, Scene::default());
        assert!(tab.with(|s| s.scroll.anchor.is_none() && s.term.selection().is_none()));
    }
    let left = shown.0.project((8. / 800., 78. / 512.)).unwrap();
    let outside = (left.0 - 4., left.1);
    send(&mut x, shown, button(ElementState::Pressed));
    send(&mut x, shown, moved(cell(shown, 3, 3)));
    send(&mut x, shown, moved(outside));
    send(&mut x, shown, button(ElementState::Released));
    send(&mut x, shown, moved(inside));
    assert_eq!(
        tab.with(|s| s.term.selection_text()).as_deref(),
        Some("abc")
    );
    tab.with(|s| s.term.advance(b"\x1b[?1002;1006h"));
    send(&mut x, shown, moved((14., 14.)));
    send(&mut x, shown, button(ElementState::Pressed));
    send(&mut x, shown, moved(inside));
    send(&mut x, shown, button(ElementState::Released));
    send(&mut x, shown, button(ElementState::Pressed));
    send(&mut x, shown, moved(outside));
    send(
        &mut x,
        shown,
        WindowEvent::CursorLeft {
            device_id: DeviceId::dummy(),
        },
    );
    send(&mut x, shown, button(ElementState::Released));
    send(&mut x, shown, button(ElementState::Released));
    send(&mut x, shown, moved(inside));
    x.surfaces.tabs.as_mut().unwrap().ime_commit("fence");
    for expected in [
        b"\x1b[<0;3;4M".as_slice(),
        b"\x1b[<32;1;4M",
        b"\x1b[<0;1;4m",
        b"fence",
    ] {
        assert_eq!(recv(&h.writes), expected);
    }
    assert_eq!(x.motion.scroll_deadline(), None);
}

#[test]
fn ime_uses_both_columns_of_a_wide_cell_and_only_visible_live_rows() {
    let mut t = xiu_term::Term::new(xiu_term::Config {
        rows: 2,
        cols: 6,
        ..Default::default()
    });
    t.advance("past\r\n界\r\nend\x1b[1;2H".as_bytes());
    let extras = TermExtras {
        scroll_top: Some(0),
        ..Default::default()
    };
    let view = PresentedTab::new(1, &t, &extras);
    let cursor = view.cursor(&t, &extras).unwrap();
    assert_eq!((cursor.row, cursor.col, cursor.width), (1, 0, 2));
    t.advance(b"\x1b[2;1H");
    assert!(view.cursor(&t, &extras).is_none());
}

fn scaled(scale: f64) -> (Camera, Grid) {
    let (camera, mut grid) = frame(Pose::FLAT);
    grid.cell = CellSize {
        width: (10. * scale) as u32,
        height: (20. * scale) as u32,
    };
    grid.cols = 784 / grid.cell.width as usize;
    grid.rows = 496 / grid.cell.height as usize;
    (camera, grid)
}

#[test]
fn scaled_drag_release_wheel_and_shift_reach_their_owner_on_both_screens() {
    for scale in [1., 1.5, 2.] {
        for alt in [false, true] {
            let h = Harness::new(Kind::Linux);
            let mut x = window(h.tab);
            x.pointer.set_scale(scale);
            x.set_modifiers(ModifiersState::empty());
            let shown = scaled(scale);
            let tab = x.surfaces.tabs.as_ref().unwrap().state.clone();
            tab.with(|s| {
                s.term.advance(&b"history\r\n".repeat(60));
                if alt {
                    s.term.advance(b"\x1b[?1049h");
                }
                s.term
                    .advance(b"\x1b[2J\x1b[6;1Habcdef\x1b[7;1Hghijkl\x1b[?1002;1006h");
            });
            finish(&mut x, FrameOutcome::Presented);
            let case = format!("scale {scale} alt {alt}");
            // The application owns an unmodified drag, its release and the wheel.
            send(&mut x, shown, moved(cell(shown, 5, 1)));
            send(&mut x, shown, button(ElementState::Pressed));
            send(&mut x, shown, moved(cell(shown, 6, 3)));
            send(&mut x, shown, button(ElementState::Released));
            x.tab_wheel_at(MouseScrollDelta::LineDelta(0., 1.), Some(shown), 1);
            for expected in [
                b"\x1b[<0;2;6M".as_slice(),
                b"\x1b[<32;4;7M",
                b"\x1b[<0;4;7m",
                b"\x1b[<64;4;7M",
            ] {
                assert_eq!(recv(&h.writes), expected, "{case}");
            }
            assert!(tab.with(|s| s.term.selection().is_none()), "{case}");
            // Shift hands the drag, release and wheel to Xiu instead.
            x.set_modifiers(ModifiersState::SHIFT);
            send(&mut x, shown, moved(cell(shown, 5, 1)));
            send(&mut x, shown, button(ElementState::Pressed));
            send(&mut x, shown, moved(cell(shown, 6, 3)));
            send(&mut x, shown, button(ElementState::Released));
            assert_eq!(
                tab.with(|s| s.term.selection_text()).as_deref(),
                Some("bcdef\nghij"),
                "{case}"
            );
            x.tab_wheel_at(MouseScrollDelta::LineDelta(0., 1.), Some(shown), 2);
            assert_eq!(tab.with(|s| s.scroll.anchor.is_some()), !alt, "{case}");
            x.surfaces.tabs.as_mut().unwrap().ime_commit("fence");
            assert_eq!(recv(&h.writes), b"fence", "{case}");
        }
    }
}

fn history_window(scale: f64) -> (Xiu<()>, (Camera, Grid)) {
    let mut x = window(Harness::new(Kind::Linux).tab);
    x.set_modifiers(ModifiersState::empty());
    x.pointer.set_scale(scale);
    x.clipboard.primary = Some(String::new());
    x.clipboard.writes = Some(Vec::new());
    let shown = scaled(scale);
    x.surfaces.tabs.as_ref().unwrap().state.with(|s| {
        s.term = xiu_term::Term::new(xiu_term::Config {
            cols: shown.1.cols,
            rows: shown.1.rows,
            ..Default::default()
        });
        let text = (0..100)
            .map(|n| format!("{n:02} alpha beta"))
            .collect::<Vec<_>>()
            .join("\r\n");
        s.term.advance(text.as_bytes());
    });
    finish(&mut x, FrameOutcome::Presented);
    (x, shown)
}

#[test]
fn outside_drag_scrolls_on_the_clock_at_each_scale_and_copies_past_one_screen() {
    for scale in [1., 1.5, 2.] {
        let (mut x, shown) = history_window(scale);
        let tab = x.surfaces.tabs.as_ref().unwrap().state.clone();
        let live = tab.with(|s| s.term.line_of(0, 0));
        let start = cell(shown, 3, 3);
        let near = (start.0, 7.);
        let far = (start.0, 8. - 5.5 * f64::from(shown.1.cell.height));
        send_at(&mut x, shown, moved(near), 0);
        assert_eq!(x.motion.scroll_deadline(), None);
        send_at(&mut x, shown, moved(start), 0);
        send_at(&mut x, shown, button(ElementState::Pressed), 0);
        send_at(&mut x, shown, moved(near), 1);
        assert_eq!(x.motion.scroll_deadline(), Some(41));
        assert!(!x.tick_selection(40));
        assert!(x.tick_selection(41));
        assert_eq!(tab.with(|s| s.scroll.anchor), Some(live - 1));
        send_at(&mut x, shown, moved(far), 43);
        send_at(
            &mut x,
            shown,
            WindowEvent::CursorLeft {
                device_id: DeviceId::dummy(),
            },
            44,
        );
        assert!(x.tick_selection(81));
        assert_eq!(tab.with(|s| s.scroll.anchor), Some(live - 7));
        while let Some(due) = x.motion.scroll_deadline() {
            assert!(x.tick_selection(due));
        }
        assert_eq!(tab.with(|s| s.scroll.anchor), Some(0));
        assert!(!x.tick_selection(10_000));
        send_at(&mut x, shown, button(ElementState::Released), 10_001);
        let text = tab.with(|s| s.term.selection_text().unwrap());
        assert!(text.starts_with("00 alpha beta\n01 alpha beta"));
        assert!(text.ends_with(&format!("\n{:02} a", live + 3)));
        assert_eq!(text.lines().count() as u64, live + 4);
        assert_eq!(x.clipboard.read_primary().as_deref(), Some(text.as_str()));
        x.copy_selection();
        assert_eq!(
            x.clipboard.text(),
            Some(copy::line_endings(&text, cfg!(windows)))
        );
        assert_eq!(x.motion.scroll_deadline(), None);
    }
}

#[test]
fn block_drag_keeps_the_nearest_column_and_scrolls_back_to_live() {
    let (mut x, shown) = history_window(1.);
    let tab = x.surfaces.tabs.as_ref().unwrap().state.clone();
    tab.with(|s| s.scroll.anchor = Some(10));
    finish(&mut x, FrameOutcome::Presented);
    x.set_modifiers(ModifiersState::ALT);
    let at = cell(shown, 1, 3);
    send(&mut x, shown, moved(at));
    send(&mut x, shown, button(ElementState::Pressed));
    send(&mut x, shown, moved((at.0, 7.)));
    assert!(x.tick_selection(40));
    assert_eq!(
        tab.with(|s| s.term.selection_text()).as_deref(),
        Some("a\na\na")
    );
    let other = cell(shown, 1, 5);
    send_at(&mut x, shown, moved((other.0, 700.)), 41);
    while let Some(due) = x.motion.scroll_deadline() {
        assert!(x.tick_selection(due));
    }
    assert_eq!(tab.with(|s| s.scroll.anchor), None);
    send(&mut x, shown, button(ElementState::Released));
    let text = tab.with(|s| s.term.selection_text().unwrap());
    assert_eq!(text, vec!["alp"; 89].join("\n"));
    assert_eq!(x.motion.scroll_deadline(), None);
}

#[test]
fn streamed_rows_and_horizontal_edges_keep_the_drag_anchor() {
    let (mut x, shown) = history_window(1.);
    let tab = x.surfaces.tabs.as_ref().unwrap().state.clone();
    let row = 5;
    let at = cell(shown, row, 3);
    send(&mut x, shown, moved(at));
    send(&mut x, shown, button(ElementState::Pressed));
    tab.with(|s| s.term.advance(b"\r\nmore\r\noutput"));
    send(&mut x, shown, moved((-3., at.1)));
    assert_eq!(x.motion.scroll_deadline(), None);
    let before = tab.with(|s| *s.term.selection().unwrap());
    assert_eq!((before.anchor.col, before.head.col), (3, 0));
    send(&mut x, shown, moved((810., at.1)));
    send(&mut x, shown, button(ElementState::Released));
    let after = tab.with(|s| *s.term.selection().unwrap());
    assert_eq!(before.anchor, after.anchor);
    assert_eq!(after.head.col, shown.1.cols - 1);
    assert_eq!(x.clipboard.read_primary().as_deref(), Some("alpha beta"));
    assert_eq!(x.motion.scroll_deadline(), None);
}

#[test]
fn word_and_line_drags_reverse_across_the_original_unit() {
    for kind in [SelKind::Words, SelKind::Lines] {
        let (mut x, shown) = history_window(1.);
        let tab = x.surfaces.tabs.as_ref().unwrap().state.clone();
        tab.with(|s| s.scroll.anchor = Some(0));
        finish(&mut x, FrameOutcome::Presented);
        let at = cell(shown, 1, 4);
        click(&mut x, shown, at, 1);
        if kind == SelKind::Lines {
            click(&mut x, shown, at, 30);
        }
        send_at(&mut x, shown, moved(at), 50);
        send_at(&mut x, shown, button(ElementState::Pressed), 50);
        send_at(&mut x, shown, moved((at.0, 7.)), 51);
        let backward = tab.with(|s| s.term.selection_text().unwrap());
        let end = cell(shown, 1, 10);
        send_at(&mut x, shown, moved(end), 52);
        send_at(&mut x, shown, button(ElementState::Released), 53);
        let (back, forward) = if kind == SelKind::Words {
            ("00 alpha beta\n01 alpha", "alpha beta")
        } else {
            ("00 alpha beta\n01 alpha beta", "01 alpha beta")
        };
        assert_eq!(backward, back);
        assert_eq!(x.clipboard.read_primary().as_deref(), Some(forward));
        assert_eq!(x.motion.scroll_deadline(), None);
    }
}

#[test]
fn selection_scroll_stops_on_release_focus_switch_close_mouse_mode_alt_resize_and_eviction() {
    for reason in [
        "release", "focus", "tab", "close", "mouse", "alt", "resize", "evict",
    ] {
        let (mut x, shown) = history_window(1.);
        let tab = x.surfaces.tabs.as_ref().unwrap().state.clone();
        tab.with(|s| s.scroll.anchor = Some(3));
        finish(&mut x, FrameOutcome::Presented);
        let at = cell(shown, 1, 3);
        send(&mut x, shown, moved(at));
        send(&mut x, shown, button(ElementState::Pressed));
        send(&mut x, shown, moved((at.0, 4.)));
        assert_eq!(x.motion.scroll_deadline(), Some(40), "{reason}");
        match reason {
            "release" => send(&mut x, shown, button(ElementState::Released)),
            "focus" => x.focus_lost(),
            "tab" => x.switch_root(),
            "close" => x.retire(x.surfaces.tabs.as_ref().unwrap().id),
            "mouse" => tab.with(|s| s.term.advance(b"\x1b[?1002h")),
            "alt" => tab.with(|s| s.term.advance(b"\x1b[?1049h")),
            "resize" => {
                x.resize_tab(Some(io::GridSize {
                    size: io::grid_size((780, 450), shown.1.cell, shown.1.margins),
                    cell: shown.1.cell,
                }));
                finish(&mut x, FrameOutcome::Presented);
            }
            _ => tab.with(|s| s.term.advance(b"\x1b[3J")),
        }
        assert!(!x.tick_selection(40), "{reason}");
        assert!(x.motion.drag.is_none(), "{reason}");
        assert_eq!(x.motion.scroll_deadline(), None, "{reason}");
    }
}

#[test]
fn pixel_mouse_clamps_a_captured_drag_and_focus_releases_it_once() {
    let h = Harness::new(Kind::Linux);
    let mut x = window(h.tab);
    x.set_modifiers(ModifiersState::empty());
    let shown = frame(Pose::FLAT);
    x.surfaces
        .tabs
        .as_ref()
        .unwrap()
        .state
        .with(|s| s.term.advance(b"\x1b[?1002;1016h"));
    send(&mut x, shown, moved((149., 129.)));
    send(&mut x, shown, button(ElementState::Pressed));
    send(&mut x, shown, moved((810., -20.)));
    send(
        &mut x,
        shown,
        WindowEvent::CursorLeft {
            device_id: DeviceId::dummy(),
        },
    );
    x.focus_lost();
    x.focused = true;
    send(&mut x, shown, button(ElementState::Released));
    x.surfaces.tabs.as_mut().unwrap().ime_commit("fence");
    for bytes in [
        b"\x1b[<0;142;122M".as_slice(),
        b"\x1b[<32;780;1M",
        b"\x1b[<0;780;1m",
        b"fence",
    ] {
        assert_eq!(recv(&h.writes), bytes);
    }
    assert_eq!(x.motion.scroll_deadline(), None);
}

#[test]
fn alternate_screen_drags_to_the_edge_without_scrolling_primary_history() {
    let (mut x, shown) = history_window(1.);
    let tab = x.surfaces.tabs.as_ref().unwrap().state.clone();
    tab.with(|s| {
        s.scroll.anchor = Some(10);
        s.term.advance(b"\x1b[?1049h\x1b[Hfirst\r\nsecond");
    });
    finish(&mut x, FrameOutcome::Presented);
    let at = cell(shown, 1, 2);
    send(&mut x, shown, moved(at));
    send(&mut x, shown, button(ElementState::Pressed));
    send(&mut x, shown, moved((at.0, -10.)));
    assert!(!x.tick_selection(1000));
    assert_eq!(tab.with(|s| s.scroll.anchor), Some(10));
    send(&mut x, shown, button(ElementState::Released));
    assert_eq!(x.clipboard.read_primary().as_deref(), Some("first\nsec"));
    assert_eq!(x.motion.scroll_deadline(), None);
}

#[test]
fn a_captured_legacy_drag_stays_within_the_report_coordinate_range() {
    let h = Harness::new(Kind::Linux);
    let mut x = window(h.tab);
    x.set_modifiers(ModifiersState::empty());
    let mut shown = frame(Pose::FLAT);
    shown.1.cols = 261;
    shown.1.cell.width = 3;
    x.surfaces
        .tabs
        .as_ref()
        .unwrap()
        .state
        .with(|s| s.term.advance(b"\x1b[?1002h"));
    send(&mut x, shown, moved((149., 129.)));
    send(&mut x, shown, button(ElementState::Pressed));
    send(&mut x, shown, moved((810., 129.)));
    send(&mut x, shown, button(ElementState::Released));
    x.surfaces.tabs.as_mut().unwrap().ime_commit("fence");
    for bytes in [
        b"\x1b[M P'".as_slice(),
        b"\x1b[M@\xff'",
        b"\x1b[M#\xff'",
        b"fence",
    ] {
        assert_eq!(recv(&h.writes), bytes);
    }
}
