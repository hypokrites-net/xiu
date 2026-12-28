mod places;
mod scrolling;
use super::*;
use crate::page::tests::{Folder, written};
use crate::window::tests::{empty_ui, stroke};
use lhtml_engine::display_list::AccessibleRegion;
use winit::event::{DeviceId, ElementState, Touch};
use xiu_core::grid::margins;

const PAGE:&str="<body style='margin:0'><div style='height:300px;width:1200px'></div>
<lm-tabs name=fruit><lm-tab value=a label=Apple>A</lm-tab><lm-tab value=b label=Berry>B</lm-tab></lm-tabs>
<lm-menu title=Tools global><lm-item value=first>First</lm-item><lm-item value=last>Last</lm-item></lm-menu>
<lm-api-cards><lm-card title=Example docs='https://example.test/'>Body</lm-card></lm-api-cards>
<div style='height:850px'></div>";

pub(super) fn window(tmp: &Folder, html: &str, scale: f64) -> Xiu<()> {
    let mut x = empty_ui(WakeSender::new((), |_, _| true));
    x.shell.as_mut().unwrap().set_overlay(false);
    x.html.loader = crate::page::loading::Loader::fixed();
    x.html.source = Some(written(&tmp.page(html)));
    x.pointer.set_size((
        (640. * scale) as u32,
        (300. * scale) as u32 + margins(scale).top,
    ));
    x.pointer.set_scale(scale);
    x.html
        .source
        .as_ref()
        .unwrap()
        .lock()
        .unwrap()
        .layout([640., 300.], scale as f32)
        .unwrap();
    x.follow_overlay();
    x
}
pub(super) fn finish(x: &mut Xiu<()>) {
    let limit = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while x.html.pending.is_some() {
        assert!(std::time::Instant::now() < limit);
        x.poll_html(0, &mut None);
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

/// Lets the page come to the end of its way, as the turns of the window's loop do.
pub(super) fn arrive(x: &mut Xiu<()>) {
    let later = x.started.elapsed().as_millis() as u64 + 1000;
    x.move_html(later, true, &mut None);
}

pub(super) fn origin(x: &Xiu<()>) -> [f32; 2] {
    x.html
        .source
        .as_ref()
        .unwrap()
        .lock()
        .unwrap()
        .origin()
        .unwrap()
}
fn regions(x: &Xiu<()>) -> Vec<AccessibleRegion> {
    x.html
        .source
        .as_ref()
        .unwrap()
        .lock()
        .unwrap()
        .regions()
        .to_vec()
}
fn focused(x: &Xiu<()>) -> String {
    regions(x).into_iter().find(|r| r.focused).unwrap().name
}
pub(super) fn key(x: &mut Xiu<()>, name: &str, mods: ModifiersState) {
    let mut k = stroke(name, name);
    k.mods = mods;
    assert!(x.html_key(&k), "{name}");
}
pub(super) fn press(x: &mut Xiu<()>, name: &str) {
    key(x, name, ModifiersState::empty());
}
fn point(x: &Xiu<()>, name: &str) -> (f64, f64) {
    let r = regions(x).into_iter().find(|r| r.name == name).unwrap();
    let b = r.bounds;
    let [left, up] = origin(x);
    let s = x.pointer.layout().scale;
    (
        f64::from(b.x + b.width / 2. - left) * s,
        f64::from(b.y + b.height / 2. - up) * s + f64::from(margins(s).top),
    )
}
fn mouse(state: ElementState) -> WindowEvent {
    WindowEvent::MouseInput {
        device_id: DeviceId::dummy(),
        state,
        button: MouseButton::Left,
    }
}
fn click(x: &mut Xiu<()>, at: (f64, f64)) {
    x.widget_pointer.point = Some(at);
    assert!(x.html_pointer(&mouse(ElementState::Pressed), 1));
    assert!(x.html_pointer(&mouse(ElementState::Released), 2));
}
fn touch(at: (f64, f64), phase: TouchPhase) -> WindowEvent {
    WindowEvent::Touch(Touch {
        device_id: DeviceId::dummy(),
        phase,
        location: PhysicalPosition::new(at.0, at.1),
        force: None,
        id: 1,
    })
}

#[test]
fn fractional_wheel_all_scroll_keys_edges_and_resize() {
    let tmp = Folder::new();
    for s in [1., 1.5, 2.] {
        let mut x = window(&tmp, PAGE, s);
        x.widget_pointer.point = Some((160. * s, 110. * s));
        assert!(!x.html_send(Command::Scroll(Motion::Top)));
        assert!(x.html_wheel(MouseScrollDelta::LineDelta(0., -0.05)));
        assert!(
            x.html_wheel(MouseScrollDelta::PixelDelta(PhysicalPosition::new(
                0.,
                -0.5 * s
            )))
        );
        assert_eq!(origin(&x), [0., 5.5]);
        for (name, pos) in [
            ("ArrowDown", [0., 45.5]),
            ("ArrowUp", [0., 5.5]),
            ("ArrowRight", [40., 5.5]),
            ("ArrowLeft", [0., 5.5]),
            ("Home", [0., 0.]),
            ("PageDown", [0., 300.]),
            (" ", [0., 600.]),
            ("PageUp", [0., 300.]),
        ] {
            press(&mut x, name);
            assert_eq!(origin(&x), pos, "{name}");
        }
        key(&mut x, " ", ModifiersState::SHIFT);
        assert_eq!(origin(&x), [0.; 2]);
        press(&mut x, "End");
        assert!(origin(&x)[1] > 600.);
        assert!(!x.html_send(Command::Scroll(Motion::Bottom)));
        press(&mut x, "Home");
        press(&mut x, "PageDown");
        let source = x.html.source.as_ref().unwrap();
        source.lock().unwrap().layout([500., 320.], 2.).unwrap();
        assert_eq!(origin(&x), [0., 300.]);
        source.lock().unwrap().layout([1400., 3000.], 1.).unwrap();
        assert_eq!(origin(&x), [0.; 2]);
    }
}

#[test]
fn focus_and_activation_follow_the_engine_and_do_not_scroll_instead() {
    let tmp = Folder::new();
    for s in [1., 1.5, 2.] {
        let mut x = window(&tmp, PAGE, s);
        press(&mut x, "Tab");
        assert_eq!(focused(&x), "Apple");
        assert!(origin(&x)[1] > 0.);
        press(&mut x, "ArrowRight");
        assert_eq!(focused(&x), "Berry");
        assert!(
            regions(&x)
                .iter()
                .any(|r| r.focused && r.selected == Some(true))
        );
        press(&mut x, "Tab");
        assert_eq!(focused(&x), "Tools");
        key(&mut x, "Tab", ModifiersState::SHIFT);
        assert_eq!(focused(&x), "Berry");
        press(&mut x, "Tab");
        press(&mut x, "Enter");
        assert_eq!(focused(&x), "First");
        press(&mut x, "ArrowDown");
        assert_eq!(focused(&x), "Last");
        press(&mut x, "Escape");
        assert_eq!(focused(&x), "Tools");
        press(&mut x, " ");
        assert_eq!(focused(&x), "First");
        press(&mut x, "Escape");
        press(&mut x, "Tab");
        assert_eq!(focused(&x), "Example");
        press(&mut x, " ");
        assert!(
            regions(&x)
                .iter()
                .any(|r| r.focused && r.expanded == Some(false))
        );
        press(&mut x, "Enter");
        press(&mut x, "Tab");
        press(&mut x, "Enter");
        assert_eq!(x.html.link.as_deref(), Some("https://example.test/"));
        assert!(x.viewer_actions.is_empty());
        assert!(x.html_answer(MenuOutcome::Back));
        assert!(x.viewer_actions.is_empty());
    }
}

#[test]
fn press_owners_and_document_coordinates_survive_interleaving() {
    let tmp = Folder::new();
    for s in [1., 1.5, 2.] {
        let mut x = window(&tmp, PAGE, s);
        press(&mut x, "PageDown");
        let at = point(&x, "Berry");
        let other = point(&x, "Apple");
        x.widget_pointer.point = Some(at);
        assert!(x.html_pointer(&mouse(ElementState::Pressed), 1));
        assert!(x.html_pointer(&touch(other, TouchPhase::Started), 2));
        assert!(x.html_pointer(&touch(other, TouchPhase::Ended), 3));
        assert_eq!(focused(&x), "Apple");
        assert!(x.html_pointer(&mouse(ElementState::Released), 4));
        assert_eq!(focused(&x), "Berry");
        x.widget_pointer.point = Some(other);
        assert!(x.html_pointer(&mouse(ElementState::Pressed), 5));
        x.widget_pointer.point = Some((20., 1.));
        assert!(x.html_pointer(&mouse(ElementState::Released), 6));
        assert_eq!(focused(&x), "Berry");
        assert!(!x.html_pointer(&mouse(ElementState::Pressed), 7));
        x.widget_pointer.point = Some(other);
        assert!(!x.html_pointer(&mouse(ElementState::Released), 8));
        assert!(x.html_pointer(&mouse(ElementState::Pressed), 9));
        x.shell.as_mut().unwrap().set_overlay(true);
        x.follow_overlay();
        assert!(x.html_pointer(&mouse(ElementState::Released), 10));
        assert_eq!(focused(&x), "Berry");
        assert!(!x.html_key(&stroke("Tab", "Tab")));
        assert!(!x.html_wheel(MouseScrollDelta::LineDelta(0., -1.)));
    }
}

#[test]
fn sibling_links_back_and_refused_paths() {
    let tmp = Folder::new();
    let path = tmp.page("initial");
    std::fs::write(
        path.with_file_name("next.html"),
        "<lm-menu title=Next></lm-menu>",
    )
    .unwrap();
    std::fs::write(
        path.parent()
            .unwrap()
            .parent()
            .unwrap()
            .join("outside.html"),
        "<lm-menu title=Outside></lm-menu>",
    )
    .unwrap();
    for href in [
        "../outside.html",
        "%2e%2e/outside.html",
        "file:outside.html",
        "//server/share",
        "next.html",
    ] {
        let mut x = window(
            &tmp,
            &format!(
                "<p style='margin:60px'><a href='{href}'><lm-icon letters=A title=Visit></lm-icon></a></p>"
            ),
            1.,
        );
        let at = point(&x, "Visit");
        click(&mut x, at);
        if href == "next.html" {
            finish(&mut x);
            assert!(regions(&x).iter().any(|r| r.name == "Next"));
            key(&mut x, "ArrowLeft", ModifiersState::ALT);
            finish(&mut x);
        }
        assert!(regions(&x).iter().any(|r| r.name == "Visit"));
    }
}

#[test]
fn no_page_leaves_input_alone() {
    let mut x = empty_ui(WakeSender::new((), |_, _| true));
    let mut deadline = Some(1234);
    assert!(!x.poll_html(200, &mut deadline));
    assert_eq!(deadline, Some(1234));
    assert_eq!(x.window_menu().items, menu::window_menu().items);
    assert_eq!(
        x.route_stroke(&chord("KeyR", "R"), false, false),
        TabKey::Root
    );
    for shown in [true, false] {
        x.shell.as_mut().unwrap().set_overlay(shown);
        x.widget_pointer.point = Some((50., 100.));
        assert!(!x.html_key(&stroke("Tab", "Tab")));
        assert!(!x.html_pointer(&mouse(ElementState::Pressed), 0));
        assert!(!x.html_wheel(MouseScrollDelta::LineDelta(1., 1.)));
        assert_eq!(x.shown(), shown);
    }
}

#[test]
fn page_failure_during_capture_releases_keys_and_composition() {
    let tmp = Folder::new();
    let mut x = window(&tmp, PAGE, 1.);
    x.html.source=Some(crate::page::tests::fail_on_relayout(&tmp.page("<lm-tabs name=fruit><lm-tab value=a>A</lm-tab><lm-tab value=b>More text</lm-tab></lm-tabs>")));
    x.widget_pointer.point = Some((140., 140.));
    assert!(x.html_pointer(&mouse(ElementState::Pressed), 0));
    x.html.loader.read = Some(slow);
    x.route_stroke(&chord("KeyR", "R"), false, false);
    assert!(x.html.pending.is_some());
    x.composing = true;
    press(&mut x, "Tab");
    press(&mut x, "ArrowRight");
    assert!(x.html.source.is_none());
    assert!(!x.composing && x.html.mouse.is_none());
    assert!(x.html.pending.is_none());
    assert!(
        x.surfaces
            .page_notice
            .as_deref()
            .unwrap()
            .contains("stopped")
    );
    assert!(x.shown());
    assert_eq!(
        x.route_stroke(&stroke("KeyA", "a"), false, false),
        TabKey::Root
    );
}

#[test]
fn tab_chord_takes_precedence_and_cancels_a_held_press() {
    let tmp = Folder::new();
    let mut x = window(&tmp, PAGE, 1.);
    let _ = x.surfaces.tabs.push("shell://", "Shell");
    assert_eq!(
        x.route_stroke(&stroke("PageDown", "PageDown"), false, false),
        TabKey::Consumed
    );
    assert_eq!(origin(&x)[1], 300.);
    x.widget_pointer.point = Some(point(&x, "Berry"));
    assert!(x.html_pointer(&mouse(ElementState::Pressed), 0));
    let mut k = stroke("Tab", "Tab");
    k.mods = ModifiersState::CONTROL;
    assert_eq!(x.route_stroke(&k, false, false), TabKey::Switch);
    x.cycle(false, true);
    assert!(x.shown());
    assert_eq!(x.surfaces.front, Front::Tab);
    assert!(x.html_pointer(&mouse(ElementState::Released), 1));
    assert!(
        !regions(&x)
            .iter()
            .any(|r| r.name == "Berry" && r.selected == Some(true))
    );
}

#[test]
fn the_keys_of_the_console_and_of_root_leave_a_page() {
    let tmp = Folder::new();
    let ctrl = ModifiersState::CONTROL;
    for (code, logical, mods, want) in [
        ("Home", "Home", ctrl | ModifiersState::ALT, TabKey::Console),
        ("KeyX", "X", ctrl | ModifiersState::SHIFT, TabKey::Commands),
    ] {
        let mut x = window(&tmp, PAGE, 1.);
        assert!(!x.shown());
        let mut k = stroke(code, logical);
        k.mods = mods;
        let route = x.route_stroke(&k, false, false);
        assert_eq!(route, want);
        // As `Xiu::key` goes on.
        match route {
            TabKey::Console => x.choose(CONSOLE),
            _ => x.switch_root(),
        }
        assert!(x.shown());
    }
}

#[test]
fn region_links_navigate_named_tabs_and_forms_warn_once() {
    let tmp = Folder::new();
    let mut x = window(
        &tmp,
        "<div style='margin:50px'><a href='#fruit/b'><lm-icon title=Jump letters=J></lm-icon></a>
    <lm-tabs name=fruit><lm-tab value=a>A</lm-tab><lm-tab value=b>B</lm-tab></lm-tabs>
    <form><button><lm-icon letters=S title=Submit></lm-icon></button></form></div>",
        1.,
    );
    let jump = point(&x, "Jump");
    click(&mut x, jump);
    assert!(
        regions(&x)
            .iter()
            .any(|r| r.name == "b" && r.selected == Some(true))
    );
    let submit = point(&x, "Submit");
    click(&mut x, submit);
    assert!(x.surfaces.menu.is_some());
    assert!(x.html_answer(MenuOutcome::Back));
    click(&mut x, submit);
    assert!(x.surfaces.menu.is_none());
    assert!(x.viewer_actions.is_empty());
}

#[test]
fn hover_drag_two_clicks_and_context_gestures() {
    let tmp = Folder::new();
    for scale in [1., 1.5, 2.] {
        let mut x = window(&tmp, PAGE, scale);
        press(&mut x, "PageDown");
        let at = point(&x, "Example");
        x.widget_pointer.point = Some(at);
        assert!(x.html_hover());
        let expanded = |x: &Xiu<()>| {
            regions(x)
                .into_iter()
                .find(|r| r.name == "Example")
                .unwrap()
                .expanded
        };
        assert!(x.html_pointer(&mouse(ElementState::Pressed), 0));
        let moved = WindowEvent::CursorMoved {
            device_id: DeviceId::dummy(),
            position: PhysicalPosition::new(at.0, at.1 + 20. * scale),
        };
        x.html_pointer(&moved, 1);
        assert!(x.html_pointer(&mouse(ElementState::Released), 2));
        assert_eq!(expanded(&x), Some(true));
        click(&mut x, at);
        assert_eq!(expanded(&x), Some(false));
        click(&mut x, at);
        assert_eq!(expanded(&x), Some(true));
        assert!(x.html_pointer(&touch(at, TouchPhase::Started), 3));
        assert!(x.html_pointer(&touch(at, TouchPhase::Moved), 4));
        assert!(x.html_pointer(&touch(at, TouchPhase::Ended), 504));
        assert_eq!(focused(&x), "First");
        x.focus_lost();
        assert!(
            regions(&x)
                .iter()
                .any(|r| r.name == "Tools" && r.expanded == Some(false))
        );
        assert!(!x.html_hover());
    }
}

#[test]
fn a_tapped_web_link_waits_for_a_separate_approval() {
    let tmp = Folder::new();
    let mut x = window(
        &tmp,
        "<p style='margin:60px'><a href='https://example.test/path'><lm-icon letters=Q title=Question></lm-icon></a></p>",
        1.5,
    );
    let at = point(&x, "Question");
    // A finger that rests is a request for a menu, not a tap.
    assert!(x.html_pointer(&touch(at, TouchPhase::Started), 0));
    assert!(x.html_pointer(&touch(at, TouchPhase::Ended), 600));
    assert!(!x.html_prompt());
    assert!(x.html_pointer(&touch(at, TouchPhase::Started), 1000));
    assert!(x.html_pointer(&touch(at, TouchPhase::Ended), 1010));
    assert!(x.viewer_actions.is_empty());
    assert!(x.html_prompt());
    assert_eq!(x.surfaces.menu.as_ref().unwrap().focus, 0);
    assert!(x.html_answer(MenuOutcome::Activate(menu::Action::OpenLink)));
    assert_eq!(
        x.viewer_actions,
        vec![xiu_term::ViewerAction::Open(
            "https://example.test/path".into()
        )]
    );
}

#[test]
fn a_page_that_scrolls_under_a_held_button_takes_no_click() {
    let tmp = Folder::new();
    let page =
        "<body style='margin:0'><div style='height:60px'></div><a href='https://example.test/'>
        <lm-icon letters=Q title=Question></lm-icon></a><div style='height:850px'></div>";
    for wheel in [false, true] {
        let mut x = window(&tmp, page, 1.);
        x.widget_pointer.point = Some(point(&x, "Question"));
        assert!(x.html_pointer(&mouse(ElementState::Pressed), 0));
        if wheel {
            // The same place again, but the page has moved in between.
            assert!(x.html_wheel(MouseScrollDelta::LineDelta(0., -1.)));
            assert!(x.html_wheel(MouseScrollDelta::LineDelta(0., 1.)));
            assert_eq!(origin(&x), [0., 0.]);
        }
        x.html_pointer(&mouse(ElementState::Released), 1);
        assert_eq!(x.html_prompt(), !wheel);
    }
}

fn typed(x: &mut Xiu<()>, text: &str) {
    for c in text.chars() {
        let mut k = stroke("Key", &c.to_string());
        k.text = Some(c.to_string());
        assert!(x.html_key(&k));
    }
}
pub(super) fn texts(x: &Xiu<()>) -> String {
    use lhtml_engine::display_list::DisplayItem;
    let mut page = x.html.source.as_ref().unwrap().lock().unwrap();
    let list = page.parts().0;
    let runs = list.items.iter().filter_map(|i| match i {
        DisplayItem::Text(run) => Some(run.text.trim()),
        _ => None,
    });
    runs.filter(|t| !t.is_empty()).collect::<Vec<_>>().join("|")
}
fn moved(x: &mut Xiu<()>, at: (f64, f64)) {
    x.widget_pointer.point = Some(at);
    x.html_pointer(
        &WindowEvent::CursorMoved {
            device_id: DeviceId::dummy(),
            position: PhysicalPosition::new(at.0, at.1),
        },
        0,
    );
}
/// A place in the window at this distance from the corner of the page's window, in CSS pixels.
fn seen(x: &Xiu<()>, left: f64, top: f64) -> (f64, f64) {
    let s = x.pointer.layout().scale;
    (left * s, top * s + f64::from(margins(s).top))
}

#[test]
fn a_link_in_running_text_takes_the_mouse_a_finger_and_the_keys() {
    let tmp = Folder::new();
    let path = tmp.page("");
    std::fs::write(path.with_file_name("next.html"), "<p>Arrived</p>").unwrap();
    let html = "<style>body {margin:0; font:20px/1} a:hover {color:red}</style>
        <p style='margin:20px'>See <a href=next.html>there</a> now</p>";
    for scale in [1., 1.5, 2.] {
        for way in ["mouse", "finger", "keys"] {
            let mut x = window(&tmp, html, scale);
            let (word, link) = (seen(&x, 30., 30.), seen(&x, 110., 30.));
            moved(&mut x, word);
            assert!(!x.html_hover());
            moved(&mut x, link);
            assert!(x.html_hover());
            match way {
                "mouse" => {
                    click(&mut x, word);
                    assert!(texts(&x).contains("there"));
                    click(&mut x, link);
                }
                "finger" => {
                    assert!(x.html_pointer(&touch(link, TouchPhase::Started), 0));
                    assert!(x.html_pointer(&touch(link, TouchPhase::Ended), 10));
                }
                _ => {
                    press(&mut x, "Tab");
                    press(&mut x, "Enter");
                }
            }
            finish(&mut x);
            assert_eq!(texts(&x), "Arrived", "{way}");
            key(&mut x, "ArrowLeft", ModifiersState::ALT);
            finish(&mut x);
            assert!(texts(&x).contains("there"));
        }
    }
}

#[test]
fn what_a_scroll_container_hides_is_not_clicked() {
    let tmp = Folder::new();
    let html = "<body style='margin:0;font:20px/20px x'>
        <div style='height:40px;overflow:auto'><div style='height:60px'></div>
        <a href='https://example.test/'><lm-icon letters=Q title=Hidden></lm-icon></a>
        <div style='height:100px'></div></div><p style='margin:0'>Below<br>Below</p>
        <div style='height:900px'></div>";
    let mut x = window(&tmp, html, 1.);
    let (inside, hidden) = (seen(&x, 10., 5.), point(&x, "Hidden"));
    assert!(hidden.1 > seen(&x, 0., 40.).1);
    click(&mut x, hidden);
    assert!(!x.html_prompt());
    // The wheel moves the container first and the page with what is left.
    x.widget_pointer.point = Some(inside);
    assert!(x.html_wheel(MouseScrollDelta::LineDelta(0., -0.5)));
    assert_eq!(origin(&x), [0.; 2]);
    let now = point(&x, "Hidden");
    assert!((hidden.1 - now.1 - 50.).abs() < 0.01);
    click(&mut x, now);
    assert!(x.html_prompt());
    assert!(x.html_answer(MenuOutcome::Back));
    x.widget_pointer.point = Some(inside);
    assert!(x.html_wheel(MouseScrollDelta::LineDelta(0., -4.)));
    let rest = origin(&x)[1];
    assert!(rest > 200. && rest < 350., "{rest}");
    press(&mut x, "Home");
}

#[test]
fn keys_scroll_the_container_that_was_scrolled_last() {
    let tmp = Folder::new();
    let html = "<body style='margin:0'><div style='height:100px;overflow:auto'>
        <div style='height:300px'></div></div><div style='height:900px'></div>";
    let mut x = window(&tmp, html, 1.);
    press(&mut x, "ArrowDown");
    assert_eq!(origin(&x), [0., 40.]);
    press(&mut x, "Home");
    x.widget_pointer.point = Some(seen(&x, 10., 50.));
    assert!(x.html_wheel(MouseScrollDelta::LineDelta(0., -0.4)));
    press(&mut x, "ArrowDown");
    press(&mut x, "PageDown");
    assert_eq!(origin(&x), [0.; 2]);
    // At its end the container leaves the keys to the page.
    press(&mut x, "End");
    press(&mut x, "PageDown");
    assert_eq!(origin(&x), [0., 300.]);
}

#[test]
fn a_box_that_sticks_is_clicked_where_it_is_seen() {
    let tmp = Folder::new();
    let html = "<body style='margin:0;font:20px/20px x'>
        <div style='position:sticky;bottom:0;height:20px'><p style='margin:0'>First</p></div>
        <div style='height:280px'></div>
        <div style='position:sticky;top:0;height:20px'><a href='https://example.test/'>
        <lm-icon letters=Q title=Head></lm-icon></a></div>
        <div style='height:900px'></div>";
    for scale in [1., 1.5] {
        let mut x = window(&tmp, html, scale);
        press(&mut x, "PageDown");
        press(&mut x, "PageDown");
        assert_eq!(origin(&x), [0., 600.]);
        let head = seen(&x, 5., 10.);
        moved(&mut x, head);
        assert!(x.html_hover());
        click(&mut x, head);
        assert!(x.html_prompt());
        assert_eq!(origin(&x), [0., 600.]);
    }
}

#[test]
fn a_field_takes_text_and_a_form_is_not_sent() {
    let tmp = Folder::new();
    let html = "<body style='margin:0;font:20px/20px x'><form action='https://example.test/'>
        <input aria-label=Name><input type=checkbox aria-label=Agree>
        <button type=button>Plain</button><button>Send</button></form>
        <div style='height:900px'></div>";
    let mut x = window(&tmp, html, 1.);
    let at = point(&x, "Name");
    // Without a field the letters do nothing and the space scrolls.
    let mut letter = stroke("KeyA", "a");
    letter.text = Some("a".into());
    assert!(!x.html_key(&letter));
    click(&mut x, at);
    typed(&mut x, "Ab c");
    assert_eq!(texts(&x), "Ab c|Plain|Send");
    press(&mut x, "Backspace");
    press(&mut x, "Home");
    press(&mut x, "Delete");
    typed(&mut x, "\u{e9}");
    assert_eq!(texts(&x), "\u{e9}b|Plain|Send");
    assert_eq!(origin(&x), [0.; 2]);
    // A shortcut is not text.
    let mut paste = stroke("KeyV", "v");
    paste.text = Some("v".into());
    paste.mods = ModifiersState::CONTROL;
    assert!(!x.html_key(&paste));
    paste.altgr = true;
    assert!(x.html_key(&paste));
    assert!(texts(&x).contains("\u{e9}vb"));

    let agreed = |x: &Xiu<()>| {
        let all = regions(x);
        all.iter().find(|r| r.name == "Agree").unwrap().selected
    };
    press(&mut x, "Tab");
    press(&mut x, " ");
    assert_eq!((agreed(&x), origin(&x)), (Some(true), [0.; 2]));
    let agree = point(&x, "Agree");
    click(&mut x, agree);
    assert_eq!(agreed(&x), Some(false));

    let plain = point(&x, "Plain");
    click(&mut x, plain);
    assert!(!x.html_prompt());
    let send = point(&x, "Send");
    click(&mut x, send);
    assert!(x.html_prompt() && x.html.link.is_none());
    assert!(x.html_answer(MenuOutcome::Back));
    click(&mut x, at);
    press(&mut x, "Enter");
    assert!(!x.html_prompt(), "told once");
    assert!(x.viewer_actions.is_empty());
}

#[test]
fn a_fragment_leads_to_any_element() {
    let tmp = Folder::new();
    let html = "<style>p:target {color:red}</style><body style='margin:0;font:20px/20px x'>
        <a href='#far%20off'>Down</a><div style='height:700px'></div><p id='far off'>Here</p>
        <div style='height:900px'></div>";
    let mut x = window(&tmp, html, 1.);
    let link = seen(&x, 10., 10.);
    click(&mut x, link);
    let there = origin(&x)[1];
    assert!((700. ..780.).contains(&there), "{there}");
}

pub(super) fn chord(code: &str, letter: &str) -> Stroke {
    let mut key = stroke(code, letter);
    key.mods = ModifiersState::CONTROL | ModifiersState::SHIFT;
    key
}

fn slow(
    _: crate::page::loading::Request,
    cancelled: &std::sync::atomic::AtomicBool,
) -> Result<Shared, String> {
    while !cancelled.load(std::sync::atomic::Ordering::Relaxed) {
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    Err("stale reply".into())
}

fn blank() -> Xiu<()> {
    let mut x = empty_ui(WakeSender::new((), |_, _| true));
    x.pointer.set_size((640, 300 + margins(1.).top));
    x.html.loader = crate::page::loading::Loader::fixed();
    x
}

#[test]
fn startup_consumes_its_path_once_and_reports_failure_in_the_window() {
    let tmp = Folder::new();
    let mut x = empty_ui(WakeSender::new((), |_, _| true));
    let path = tmp.page("");
    x.html.startup = Some(path);
    x.start_html();
    assert!(x.html.pending.is_some());
    finish(&mut x);
    assert!(x.surfaces.page_notice.as_deref().unwrap().contains("empty"));
    assert!(x.shown() && x.html.source.is_none());
    tmp.page("<p>Now present</p>");
    x.start_html();
    assert!(x.html.pending.is_none());
}

#[test]
fn confirm_path_or_drop_and_return_to_the_terminal() {
    let tmp = Folder::new();
    let path = tmp.page("<p>Here</p>");
    for file in ["index.html", "space name.HTM", "other.xhtml"] {
        let path = path.with_file_name(file);
        std::fs::write(&path, "<html><body><p>Here</p></body></html>").unwrap();
        for address in [true, false] {
            let mut x = blank();
            if address {
                x.ask_address();
                x.address_ime(&Ime::Commit(path.to_str().unwrap().into()));
                x.address_key(&stroke("Enter", "Enter"), &tabs::Launchers::native());
            } else {
                x.file_event(&WindowEvent::DroppedFile(path.clone()));
                assert!(x.flush_file_drop(1));
            }
            assert!(x.html.pending.is_none());
            assert_eq!(x.surfaces.widget().unwrap().title_lines[1], file);
            assert!(x.html_answer(MenuOutcome::Activate(menu::Action::OpenLink)));
            finish(&mut x);
            assert_eq!(
                x.surfaces.page_name.as_deref(),
                Some(file),
                "{:?}",
                x.surfaces.page_notice
            );
            assert_eq!(texts(&x), "Here");
            assert_eq!(x.page_title(), Some(tab_window_title(Some(file), "")));
            assert!(x.html_ready());
            assert!(x.surfaces.tabs.order.is_empty());
            assert_eq!(
                x.route_stroke(&chord("KeyH", "H"), false, false),
                TabKey::Consumed
            );
            assert!(x.shown() && x.html.source.is_none() && x.surfaces.page_name.is_none());
            assert_eq!(
                x.route_stroke(&stroke("KeyA", "a"), false, false),
                TabKey::Root
            );
        }
    }
}

#[test]
fn a_page_is_called_by_its_title_while_it_is_seen_and_the_address_line_has_its_keys() {
    let tmp = Folder::new();
    let path = tmp.page(
        "<html><head><title>\n Notes\n  of \u{202e}May </title></head><body><p>Here</p></body></html>",
    );
    let mut x = blank();
    x.open_html(path);
    finish(&mut x);
    let title = x.front_title();
    assert!(title.starts_with("Notes of ") && title.ends_with("May"));
    assert!(!title.contains('\u{202e}'));
    assert_eq!(x.page_title(), Some(tab_window_title(Some(&title), "")));
    // The line of an address opens over it, and then the page gets no key and no click.
    assert!(x.html_ready());
    x.ask_address();
    assert!(!x.shown() && x.html_visible() && !x.html_ready());
    let mut a = stroke("KeyA", "a");
    a.text = Some("a".into());
    assert_eq!(x.route_stroke(&a, false, false), TabKey::Address);
    assert!(x.html_at((100., 100.)).is_none());
    x.address_key(&stroke("Escape", "Escape"), &tabs::Launchers::native());
    assert!(x.html_ready());
    // The text over it has its own title.
    x.choose(ROOT);
    assert_eq!(x.front_title(), "Commands of Xiu");
    assert_eq!(x.page_title(), None);
}

/// A page has the room beside the row of tabs, wherever that is, and none of it lies under the row.
#[test]
fn a_page_is_opened_with_the_room_that_the_row_leaves() {
    use xiu_core::controls::RowAt;
    let tmp = Folder::new();
    let path = tmp.page("<p>Here</p>");
    let cell = xiu_core::grid::CellSize {
        width: 8,
        height: 16,
    };
    let title = margins(1.).top;
    for (at, top) in [(RowAt::Bottom, title), (RowAt::Top, title + 16)] {
        let mut x = blank();
        let size @ (_, height) = x.pointer.layout().size;
        x.widget_pointer.bars = xiu_render::TabHits::new(size, cell, 1., at, Default::default());
        let row = x.widget_pointer.bars.strip().unwrap();
        x.open_html(path.clone());
        finish(&mut x);
        let page = x.html.source.clone().unwrap();
        assert_eq!(
            page.lock().unwrap().viewport().height,
            (height - title - 16) as f32
        );
        // A click reaches it from its first line to its last, and not on the row. The window's own edge, by which it
        // is resized, keeps its clicks.
        let last = match at {
            RowAt::Bottom => row.y - 1,
            RowAt::Top => height - 12,
        };
        for (y, hit) in [(top, true), (last, true), (row.y + 1, false)] {
            let there = x.html_at((100., f64::from(y) + 0.5)).is_some();
            assert_eq!(there, hit, "{at:?} {y}");
        }
    }
}

#[test]
fn terminal_drop_defaults_to_quoted_paste_and_can_open_instead() {
    use crate::window::tests::{recv, ui};
    let tmp = Folder::new();
    let path = tmp.page("<p>Here</p>");
    let h = crate::tab::tests::Harness::new(xiu_pty::lifecycle::Kind::Linux);
    let mut x = ui(h.tab);
    x.html.loader = crate::page::loading::Loader::fixed();
    for action in [
        menu::Action::Cancel,
        menu::Action::Paste,
        menu::Action::OpenLink,
    ] {
        x.file_event(&WindowEvent::DroppedFile(path.clone()));
        assert!(x.flush_file_drop(1));
        let menu = x.surfaces.widget().unwrap();
        assert_eq!(menu.items[menu.focus].action, menu::Action::Paste);
        assert!(h.writes.try_recv().is_err());
        // Hidden under the question, the text comes back with what is pasted into it.
        x.shell.as_mut().unwrap().set_overlay(false);
        assert!(x.html_answer(MenuOutcome::Activate(action)));
        assert_eq!(x.shown(), action == menu::Action::Paste);
        x.shell.as_mut().unwrap().set_overlay(true);
        if action == menu::Action::Paste {
            assert_eq!(recv(&h.writes), format!("'{}'", path.display()).as_bytes());
        }
        finish(&mut x);
        assert_eq!(x.html_ready(), action == menu::Action::OpenLink);
        assert!(h.writes.try_recv().is_err());
    }
}

#[test]
fn refusal_keeps_the_previous_document_and_names_only_the_file() {
    let tmp = Folder::new();
    let path = tmp.page("<p>Previous</p>");
    let mut x = blank();
    x.open_html(path.clone());
    finish(&mut x);
    let old = x.html.source.clone().unwrap();
    let bad = path.with_file_name("bad.html");
    for reason in ["empty", "UTF-8", "64 MiB", "cannot read", "Invalid"] {
        match reason {
            "empty" => std::fs::write(&bad, "").unwrap(),
            "UTF-8" => std::fs::write(&bad, [0xff]).unwrap(),
            "64 MiB" => std::fs::File::create(&bad)
                .unwrap()
                .set_len(lhtml_resource::MAX_FILE_BYTES + 1)
                .unwrap(),
            "cannot read" => std::fs::remove_file(&bad).unwrap(),
            _ => std::fs::write(
                &bad,
                format!(
                    "{}text{}",
                    "<div style='opacity:0.5'>".repeat(40),
                    "</div>".repeat(40)
                ),
            )
            .unwrap(),
        }
        x.open_html(bad.clone());
        finish(&mut x);
        let notice = x.surfaces.page_notice.as_ref().unwrap();
        assert!(
            notice.contains(reason) && !notice.contains("site"),
            "{notice}"
        );
        assert!(std::sync::Arc::ptr_eq(
            x.html.source.as_ref().unwrap(),
            &old
        ));
        assert_eq!(x.surfaces.page_name.as_deref(), Some("index.html"));
        assert_eq!(texts(&x), "Previous");
    }
}

#[test]
fn slow_load_can_be_cancelled_superseded_or_closed() {
    let tmp = Folder::new();
    let path = tmp.page("<p>Old</p>");
    let newer = path.with_file_name("new.html");
    std::fs::write(&newer, "<p>New</p>").unwrap();
    let mut x = blank();
    let fixed = x.html.loader.read;
    x.html.loader.read = Some(slow);
    x.open_html(path.clone());
    let mut deadline = None;
    let start = x.html.pending.as_ref().unwrap().started;
    assert!(!x.poll_html(start, &mut deadline));
    assert!(deadline.is_some());
    assert!(x.poll_html(start + 250, &mut deadline));
    assert!(x.surfaces.page_notice.as_ref().unwrap().contains("Esc"));
    assert_eq!(
        x.route_stroke(&stroke("Escape", "Escape"), false, false),
        TabKey::Consumed
    );
    assert!(x.html.pending.is_none() && x.surfaces.page_notice.is_none());
    // Hold an actual loaded session in the worker until its successor starts.
    use std::sync::atomic::{AtomicBool, Ordering};
    static READY: AtomicBool = AtomicBool::new(false);
    x.html.loader.read = Some(|req, cancelled| {
        let old = written(&req.path()?);
        READY.store(true, Ordering::Release);
        let _ = slow(req, cancelled);
        Ok(old)
    });
    x.open_html(path.clone());
    let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !READY.load(Ordering::Acquire) {
        assert!(std::time::Instant::now() < until);
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    x.html.loader.read = fixed;
    x.open_html(newer);
    finish(&mut x);
    assert_eq!(texts(&x), "New");
    x.html.loader.read = Some(slow);
    x.open_html(path);
    x.route_stroke(&chord("KeyH", "H"), false, false);
    assert!(x.html.pending.is_none() && x.html.source.is_none() && x.shown());
    assert!(!x.poll_html(500, &mut None));
}

#[test]
fn explicit_reload_matches_folds_and_clamps_scroll_after_edits() {
    let tmp = Folder::new();
    let body = "<details id=keep><summary>Open</summary><p>Body</p></details><div style='height:1600px'></div>";
    let path = tmp.page(body);
    let mut x = blank();
    x.open_html(path.clone());
    finish(&mut x);
    let summary = regions(&x).into_iter().find(|r| r.name == "Open").unwrap();
    x.html_send(Command::Activate(summary.node));
    assert!(texts(&x).contains("Body"));
    press(&mut x, "PageDown");
    arrive(&mut x);
    let place = origin(&x);
    assert!(place[1] > 0.);
    tmp.page(&format!("<p>Added</p>{body}"));
    x.sync_html();
    assert!(!texts(&x).contains("Added"));
    x.route_stroke(&chord("KeyR", "R"), false, false);
    finish(&mut x);
    assert!(texts(&x).contains("Added") && texts(&x).contains("Body"));
    assert_eq!(origin(&x), place);
    tmp.page("<details id=other><summary>Open</summary><p>Different</p></details>");
    for (action, label) in [
        (menu::Action::ReloadPage, "Reload page"),
        (menu::Action::ClosePage, "Close page"),
    ] {
        x.open_menu();
        let m = x.surfaces.menu.as_mut().unwrap();
        let i = m.items.iter().position(|r| r.action == action).unwrap();
        assert_eq!(m.items[i].spoken.name.as_deref(), Some(label));
        assert!(m.items[i].spoken.shortcut.is_some());
        let outcome = menu::activate(m, i);
        assert!(x.html_answer(outcome));
        finish(&mut x);
        if action == menu::Action::ReloadPage {
            assert!(!texts(&x).contains("Different"));
            assert_eq!(origin(&x), [0., 0.]);
        }
    }
    assert!(x.shown() && x.html.source.is_none());
}

#[test]
fn a_page_that_comes_or_goes_has_the_keys_and_not_a_control() {
    let tmp = Folder::new();
    let path = tmp.page("<a href='https://example.test/'>there</a>");
    let mut x = blank();
    let ring = |x: &mut Xiu<()>| {
        assert!(x.ring_key(&chord("F6", "F6")).is_some());
        // While the keys stand there the page has none.
        assert!(!x.html_key(&stroke("Tab", "Tab")));
    };
    let page = |x: &mut Xiu<()>| {
        finish(x);
        assert!(x.pointer.focus.current().is_none());
        assert!(x.ring_key(&stroke("Tab", "Tab")).is_none());
        press(x, "Tab");
    };
    ring(&mut x);
    x.open_html(path);
    page(&mut x);
    // The menu's own choice at once, and the page again when it is there.
    ring(&mut x);
    x.open_menu();
    assert!(x.html_answer(MenuOutcome::Activate(menu::Action::ReloadPage)));
    assert!(x.pointer.focus.current().is_none());
    ring(&mut x);
    page(&mut x);
    ring(&mut x);
    x.stopped_html();
    assert!(x.pointer.focus.current().is_none());
    assert!(x.ring_key(&stroke("a", "a")).is_none());
}

#[test]
fn a_hundred_closes_release_sources_and_leave_no_history() {
    let tmp = Folder::new();
    let mut x = blank();
    let profiles = x.shell.as_ref().unwrap().profiles().clone();
    for n in 0..100 {
        x.open_html(tmp.page(&format!("<p>{n}</p>")));
        finish(&mut x);
        let source = std::sync::Arc::downgrade(x.html.source.as_ref().unwrap());
        x.end_html();
        assert!(source.upgrade().is_none());
        assert!(x.html.pending.is_none() && x.surfaces.tabs.order.is_empty());
        assert!(x.surfaces.page_name.is_none() && x.surfaces.page_notice.is_none());
    }
    assert_eq!(x.shell.as_ref().unwrap().profiles(), &profiles);
    assert!(x.shell.as_mut().unwrap().take_profile_change().is_none());
    assert!(blank().html.source.is_none());
}

#[test]
fn several_dropped_files_are_one_paste_and_never_a_page() {
    use crate::window::tests::{recv, ui};
    let tmp = Folder::new();
    let path = tmp.page("<p>Here</p>");
    let h = crate::tab::tests::Harness::new(xiu_pty::lifecycle::Kind::Linux);
    let mut x = ui(h.tab);
    let other = path.with_file_name("other.html");
    for p in [&path, &other] {
        x.file_event(&WindowEvent::DroppedFile(p.clone()));
    }
    x.flush_file_drop(1);
    assert!(x.surfaces.widget().is_none());
    let pasted = format!("'{}' '{}'", path.display(), other.display());
    assert_eq!(recv(&h.writes), pasted.as_bytes());
}

#[test]
fn a_page_that_is_ready_waits_for_an_open_address_field() {
    let tmp = Folder::new();
    let mut x = blank();
    x.open_html(tmp.page("<p>Here</p>"));
    x.ask_address();
    for _ in 0..200 {
        assert!(!x.poll_html(0, &mut None));
        assert!(x.html.pending.is_some() && x.html.source.is_none());
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    x.surfaces.address = None;
    finish(&mut x);
    assert_eq!(texts(&x), "Here");
}

#[test]
fn stalled_loads_take_two_workers_and_only_the_newest_waits() {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};
    static STARTED: AtomicUsize = AtomicUsize::new(0);
    static GO: AtomicBool = AtomicBool::new(false);
    let tmp = Folder::new();
    let path = tmp.page("<p>Here</p>");
    let mut x = blank();
    // An engine call in progress does not look at the cancellation.
    x.html.loader.read = Some(|req, _| {
        STARTED.fetch_add(1, SeqCst);
        while !GO.load(SeqCst) {
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        Ok(written(&req.path()?))
    });
    let limit = std::time::Instant::now() + std::time::Duration::from_secs(10);
    for n in 1..=5 {
        x.open_html(path.clone());
        while n <= 2 && STARTED.load(SeqCst) < n {
            assert!(std::time::Instant::now() < limit);
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }
    std::thread::sleep(std::time::Duration::from_millis(100));
    let started = STARTED.load(SeqCst);
    GO.store(true, SeqCst);
    finish(&mut x);
    assert!(started <= 2, "{started}");
    assert!(STARTED.load(SeqCst) <= 3, "the ones between never start");
    assert_eq!(texts(&x), "Here");
}

#[test]
fn back_returns_to_the_place_the_link_was_followed_from() {
    let tmp = Folder::new();
    let html = "<body style='margin:0;font:20px/20px x'><div style='height:700px'></div>
        <a href='next.html'>Next</a><div style='height:900px'></div>";
    let mut x = window(&tmp, html, 1.);
    let next = tmp.page(html).with_file_name("next.html");
    std::fs::write(next, "<p>Second</p>").unwrap();
    press(&mut x, "PageDown");
    press(&mut x, "PageDown");
    let place = origin(&x);
    assert!(place[1] > 0.);
    let link = seen(&x, 5., 710. - f64::from(place[1]));
    click(&mut x, link);
    finish(&mut x);
    assert_eq!(texts(&x), "Second");
    x.html_send(Command::Back);
    finish(&mut x);
    assert!(texts(&x).contains("Next"));
    assert_eq!(origin(&x), place);
}

/// The folder of an open page gives way to another. Windows refuses a link for a folder at once,
/// so there it is the folder's name that changes, which only its letters tell.
#[test]
fn a_page_whose_folder_changed_is_refused_at_the_next_load() {
    let tmp = Folder::new();
    let path = tmp.page("<p>Mine</p>");
    let site = path.parent().unwrap();
    let moved = site.with_file_name(if cfg!(windows) { "SITE" } else { "moved" });
    let mut x = blank();
    x.open_html(path.clone());
    finish(&mut x);
    std::fs::rename(site, &moved).unwrap();
    std::fs::write(moved.join("index.html"), "<p>Other</p>").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&moved, site).unwrap();
    x.route_stroke(&chord("KeyR", "R"), false, false);
    finish(&mut x);
    assert_eq!(texts(&x), "Mine");
    let notice = x.surfaces.page_notice.as_deref().unwrap();
    assert!(notice.contains("the page folder changed"), "{notice}");
    // Opened anew it is a page like any other.
    x.open_html(moved.join("index.html"));
    finish(&mut x);
    assert_eq!(texts(&x), "Other");
}

const CTRL: ModifiersState = ModifiersState::CONTROL;
const TEXT: &str = "<body style='margin:0;font:20px/40px x'><p style='margin:0'>One two</p>
    <p style='margin:0'>Three <a href=next.html>four</a> five</p>
    <div style='height:900px'></div>";

fn routed(x: &mut Xiu<()>, code: &str, letter: &str, mods: ModifiersState) {
    let mut k = stroke(code, letter);
    k.mods = mods;
    assert_eq!(x.route_stroke(&k, false, false), TabKey::Consumed);
    k.pressed = false;
    x.route_stroke(&k, false, false);
}
fn drag(x: &mut Xiu<()>, from: (f64, f64), to: (f64, f64)) {
    moved(x, from);
    assert!(x.html_pointer(&mouse(ElementState::Pressed), 1));
    moved(x, to);
    assert!(x.html_pointer(&mouse(ElementState::Released), 2));
}
/// What Ctrl+C copies now, if anything.
fn copied(x: &mut Xiu<()>) -> Option<String> {
    x.clipboard.writes = Some(Vec::new());
    routed(x, "KeyC", "c", CTRL);
    let text = x.clipboard.writes.take().unwrap().pop()?;
    Some(text.replace("\r\n", "\n"))
}
/// Where the selection is painted, in CSS pixels of the document.
fn marks(x: &Xiu<()>) -> Vec<[f32; 4]> {
    use lhtml_engine::display_list::DisplayItem;
    let mut page = x.html.source.as_ref().unwrap().lock().unwrap();
    let items = page.parts().0.items.iter();
    let marks = items.filter_map(|i| match i {
        DisplayItem::Rect { rect: r, color, .. } if color.b == 230 => {
            Some([r.x, r.y, r.width, r.height])
        }
        _ => None,
    });
    marks.collect()
}

#[test]
fn the_mouse_selects_text_which_is_copied() {
    let tmp = Folder::new();
    for scale in [1., 1.5, 2.] {
        let mut x = window(&tmp, TEXT, scale);
        x.clipboard.primary = Some("before".into());
        assert_eq!(copied(&mut x), None);
        // The fixed font has square letters of 20 pixels. From the second word into the link.
        let (from, to) = (seen(&x, 81., 20.), seen(&x, 163., 60.));
        drag(&mut x, from, to);
        assert!(x.html.pending.is_none(), "a drag follows no link");
        assert_eq!(marks(&x).len(), 3);
        assert_eq!(copied(&mut x).unwrap(), "two\nThree fo");
        assert_eq!(x.clipboard.primary.as_deref(), Some("two\nThree fo"));
        // Backwards it is the same text.
        drag(&mut x, to, from);
        assert_eq!(copied(&mut x).unwrap(), "two\nThree fo");
        // The mouse over a link lays the page out again. The text is the same.
        moved(&mut x, to);
        assert_eq!(copied(&mut x).unwrap(), "two\nThree fo");
        // Past the end of the text the nearest of it counts, and the wheel goes on with it.
        moved(&mut x, from);
        assert!(x.html_pointer(&mouse(ElementState::Pressed), 1));
        let below = seen(&x, 600., 250.);
        moved(&mut x, below);
        assert_eq!(copied(&mut x).unwrap(), "two\nThree four five");
        assert!(x.html_wheel(MouseScrollDelta::LineDelta(0., -0.4)));
        assert_eq!(origin(&x), [0., 40.]);
        let first = seen(&x, 41., 20.);
        moved(&mut x, first);
        assert_eq!(copied(&mut x).unwrap(), "two\nTh");
        assert!(x.html_wheel(MouseScrollDelta::LineDelta(0., 0.4)));
        assert_eq!(copied(&mut x).unwrap(), "e ");
        assert!(x.html_pointer(&mouse(ElementState::Released), 2));
        // A click and Escape let go of it. A small move is a click still.
        let away = seen(&x, 300., 100.);
        drag(&mut x, away, (away.0 + 3., away.1));
        assert_eq!((copied(&mut x), marks(&x).len()), (None, 0));
        routed(&mut x, "KeyA", "a", CTRL);
        assert_eq!(copied(&mut x).unwrap(), "One two\nThree four five");
        press(&mut x, "Escape");
        assert_eq!(copied(&mut x), None);
        x.clipboard.primary = Some("before".into());
        // Over the middle of a letter, and still a click.
        let (from, to) = (seen(&x, 167., 60.), seen(&x, 173., 60.));
        drag(&mut x, from, to);
        assert!(x.html.pending.is_some(), "the link was clicked");
        assert_eq!(x.clipboard.primary.as_deref(), Some("before"));
    }
}

#[test]
fn a_selection_goes_with_the_text_it_was_made_in() {
    let tmp = Folder::new();
    let html = "<body style='margin:0;font:20px/20px x'><details><summary>More</summary><p>Body</p></details>
        <p>One two three</p>";
    let mut x = window(&tmp, html, 1.);
    routed(&mut x, "KeyA", "a", CTRL);
    assert!(copied(&mut x).unwrap().contains("One two three"));
    let more = regions(&x).into_iter().find(|r| r.name == "More").unwrap();
    x.html_send(Command::Activate(more.node));
    assert!(texts(&x).contains("Body"));
    assert_eq!((copied(&mut x), marks(&x).len()), (None, 0));
    // Another button, a menu in between and a page that was closed select nothing.
    let (from, to) = (seen(&x, 5., 5.), seen(&x, 300., 200.));
    moved(&mut x, from);
    assert!(x.html_pointer(&mouse(ElementState::Pressed), 1));
    x.cancel_html_press();
    moved(&mut x, to);
    assert_eq!(copied(&mut x), None);
    x.html_pointer(&mouse(ElementState::Released), 2);
    // A clipboard that fails is told, and the selection stays for another try.
    routed(&mut x, "KeyA", "a", CTRL);
    x.clipboard.writes = Some(Vec::new());
    x.clipboard.failures = 2;
    routed(&mut x, "KeyC", "c", CTRL);
    assert!(
        x.surfaces
            .page_notice
            .as_ref()
            .unwrap()
            .contains("Copy failed")
    );
    assert!(copied(&mut x).is_some());
}

const FIELDS: &str = "<body style='margin:0;font:20px/20px x'>
    <input aria-label=Name><input type=password aria-label=Secret>
    <textarea aria-label=Notes></textarea><button type=button>Plain</button>
    <div style='height:900px'></div>";

#[test]
fn a_field_takes_the_clipboard() {
    let tmp = Folder::new();
    let mut x = window(&tmp, FIELDS, 1.);
    let paste = |x: &mut Xiu<()>, text: &str| {
        x.clipboard.writes = Some(vec![text.into()]);
        routed(x, "KeyV", "v", CTRL);
        routed(x, "Insert", "Insert", ModifiersState::SHIFT);
    };
    let before = texts(&x);
    paste(&mut x, "x");
    paste(&mut x, &"y".repeat((1 << 20) + 1));
    assert_eq!(texts(&x), before, "no field has the focus");
    assert!(x.surfaces.page_notice.is_none());
    let name = point(&x, "Name");
    click(&mut x, name);
    paste(&mut x, "a\r\nb\u{1b}");
    assert!(texts(&x).starts_with("abab|"), "{}", texts(&x));
    routed(&mut x, "KeyA", "a", CTRL);
    assert_eq!(copied(&mut x), None, "the engine cannot select in a field");
    let notes = point(&x, "Notes");
    click(&mut x, notes);
    paste(&mut x, "1\r\n2 ");
    assert!(texts(&x).contains("1|2 1|2"), "{}", texts(&x));
    let before = texts(&x);
    paste(&mut x, &"y".repeat((1 << 20) + 1));
    assert_eq!(texts(&x), before);
    assert!(
        x.surfaces
            .page_notice
            .as_ref()
            .unwrap()
            .contains("Too much")
    );
    // What is typed into a password field is not shown, so it is not copied either.
    let secret = point(&x, "Secret");
    click(&mut x, secret);
    paste(&mut x, "abc");
    press(&mut x, "Tab");
    press(&mut x, "Tab");
    routed(&mut x, "KeyA", "a", CTRL);
    let all = copied(&mut x).unwrap();
    assert!(
        all.contains("\u{2022}\u{2022}") && !all.contains("abc"),
        "{all}"
    );
}

#[test]
fn an_input_method_composes_in_a_field() {
    let tmp = Folder::new();
    for scale in [1., 1.5, 2.] {
        let mut x = window(&tmp, FIELDS, scale);
        let preedit = |x: &mut Xiu<()>, text: &str| {
            x.ime_input(1, Ime::Preedit(text.into(), Some((0, 0))));
        };
        let name = |x: &Xiu<()>| texts(x).split('|').next().unwrap().to_owned();
        let system = xiu_term::layout::Layout::System;
        assert!(!x.ime_enabled(system, false), "nothing takes text");
        preedit(&mut x, "\u{304b}");
        assert!(!texts(&x).contains('\u{304b}'));
        assert_eq!(x.html_caret(), None);

        let field = point(&x, "Name");
        click(&mut x, field);
        assert!(x.ime_enabled(system, false));
        typed(&mut x, "ab");
        press(&mut x, "ArrowLeft");
        let caret = x.html_caret().unwrap();
        for text in ["\u{304b}", "\u{304b}\u{306a}", "\u{4eee}"] {
            preedit(&mut x, text);
            assert_eq!(name(&x), format!("a{text}b"));
        }
        // Keys are the input method's meanwhile.
        press(&mut x, "Backspace");
        assert_eq!(name(&x), "a\u{4eee}b");
        x.ime_input(1, Ime::Preedit(String::new(), None));
        x.ime_input(1, Ime::Commit("\u{4eee}\u{540d}".into()));
        assert_eq!(name(&x), "a\u{4eee}\u{540d}b");
        // The candidates go to the caret, in pixels of the window.
        let now = x.html_caret().unwrap();
        assert_eq!((now.y, now.height), (caret.y, caret.height));
        assert!(now.x > caret.x && now.width <= 2, "{now:?}");
        assert!(f64::from(now.y) >= f64::from(margins(scale).top) && now.height > 0);

        // Whatever ends a composition takes it out of the field, and a late commit stays out.
        for way in ["menu", "click", "blur", "off"] {
            x.focused = true;
            click(&mut x, field);
            preedit(&mut x, "\u{3042}");
            assert!(name(&x).contains('\u{3042}'));
            match way {
                "menu" => {
                    x.open_menu();
                    x.surfaces.menu = None;
                }
                "click" => {
                    let plain = point(&x, "Plain");
                    click(&mut x, plain);
                    click(&mut x, field);
                }
                "blur" => {
                    x.focus_lost();
                    x.focused = true;
                }
                _ => {
                    x.ime_input(1, Ime::Disabled);
                }
            }
            assert_eq!(name(&x), "a\u{4eee}\u{540d}b", "{way}");
            if way != "off" {
                x.ime_input(1, Ime::Commit("\u{3042}".into()));
                assert_eq!(name(&x), "a\u{4eee}\u{540d}b", "{way}");
            }
        }
        // A screen reader's press goes to the page without the window's own keys and mouse.
        preedit(&mut x, "\u{3042}");
        let plain = regions(&x).into_iter().find(|r| r.name == "Plain").unwrap();
        x.html_send(Command::Activate(plain.node));
        x.composing = false;
        assert_eq!(name(&x), "a\u{4eee}\u{540d}b");
        // A password is not shown to an input method.
        let secret = point(&x, "Secret");
        click(&mut x, secret);
        assert!(!x.ime_enabled(system, false));
        preedit(&mut x, "\u{304b}");
        assert_eq!(x.html_caret().map(|c| c.width <= 2), Some(true));
        assert!(!texts(&x).contains('\u{2022}'));
    }
}
