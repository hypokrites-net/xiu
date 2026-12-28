//! How the wheel, the keys and the scroll bar move a page.
use super::places::{prefer, turn};
use super::*;
use crate::page::Bar;

/// 3000 pixels high in a window of 300, with a link at each place that a test presses.
const LONG: &str = "<body style='margin:0;font:20px/20px x'>
    <a href='https://wide.test/' style='display:block;height:3000px'>Wide</a>";

/// A window that may move, with the time at which its page starts to.
fn long(tmp: &Folder, html: &str, scale: f64) -> (Xiu<()>, u64) {
    let mut x = window(tmp, html, scale);
    // Later times then lie before the next event, whose time is the real one.
    x.started -= std::time::Duration::from_secs(100);
    prefer(&mut x, false);
    x.widget_pointer.point = Some(seen(&x, 100., 100.));
    let now = now(&x);
    turn(&mut x, now, true);
    (x, now)
}

fn now(x: &Xiu<()>) -> u64 {
    x.started.elapsed().as_millis() as u64
}

fn notch(x: &mut Xiu<()>, lines: f32) -> u64 {
    assert!(x.html_wheel(MouseScrollDelta::LineDelta(0., -lines)));
    now(x)
}

fn bar(x: &Xiu<()>) -> Option<Bar> {
    x.html.source.as_ref().unwrap().lock().unwrap().bar()
}

/// A page that jumps loses the place where one reads. And when it has arrived the window has nothing more to do.
#[test]
fn a_notch_moves_the_page_along_a_short_way_and_then_it_rests() {
    let tmp = Folder::new();
    let (mut x, _) = long(&tmp, LONG, 1.);
    let start = notch(&mut x, 1.);
    assert_eq!(origin(&x)[1], 0., "it only sets off");
    let mut last = 0.;
    for part in [30, 60, 90] {
        let (drawn, next) = turn(&mut x, start + part, true);
        let at = origin(&x)[1];
        assert!(drawn && last < at && at < 100., "{at} after {part}");
        assert!(next.is_some_and(|next| next > start + part && next < start + part + 17));
        assert_eq!(at.fract(), 0., "between two pixels all would look softer");
        last = at;
    }
    assert!(last > 80., "it is quick at first: {last}");
    assert_eq!(turn(&mut x, start + 125, true), (true, None));
    assert_eq!(origin(&x)[1], 100.);
    // While nothing moves no frame is drawn.
    assert_eq!(turn(&mut x, start + 140, true), (false, None));
}

/// Who turns the wheel quickly goes as far as the notches say, not only as far as the page had come.
#[test]
fn a_further_notch_adds_to_the_way() {
    let tmp = Folder::new();
    let (mut x, _) = long(&tmp, LONG, 1.);
    let start = notch(&mut x, 1.);
    turn(&mut x, start + 40, true);
    notch(&mut x, 2.);
    let start = notch(&mut x, 1.);
    assert!(origin(&x)[1] < 100.);
    turn(&mut x, start + 200, true);
    assert_eq!(origin(&x)[1], 400.);
    // And back, over the start of the page.
    let start = notch(&mut x, -9.);
    turn(&mut x, start + 200, true);
    assert_eq!(origin(&x)[1], 0.);
}

/// A touchpad says each small step itself. A way for each would lag behind the fingers.
#[test]
fn the_fine_steps_of_a_touchpad_go_through_at_once() {
    let tmp = Folder::new();
    let (mut x, _) = long(&tmp, LONG, 2.);
    let steps = [
        (MouseScrollDelta::LineDelta(0., -0.25), 25.),
        (
            MouseScrollDelta::PixelDelta(PhysicalPosition::new(0., -14.)),
            32.,
        ),
    ];
    for (delta, at) in steps {
        assert!(x.html_wheel(delta));
        assert_eq!(origin(&x)[1], at);
    }
    // The way that a notch has begun is not lost. Neither does it go on after the step.
    notch(&mut x, 1.);
    assert!(x.html_wheel(MouseScrollDelta::LineDelta(0., 0.25)));
    assert_eq!(origin(&x)[1], 107.);
    let later = now(&x) + 200;
    assert_eq!(turn(&mut x, later, true), (false, None));
    // One that ends where the page is just now ends the way as well.
    notch(&mut x, 1.);
    assert!(
        x.html_wheel(MouseScrollDelta::PixelDelta(PhysicalPosition::new(
            0., 200.
        )))
    );
    let later = now(&x) + 200;
    turn(&mut x, later, true);
    assert_eq!(origin(&x)[1], 107.);
}

/// Motion makes some people ill, and they have told the system so.
#[test]
fn with_less_motion_the_page_jumps() {
    let tmp = Folder::new();
    let (mut x, _) = long(&tmp, LONG, 1.);
    // Asked for while the page is on its way, it ends that.
    notch(&mut x, 1.);
    prefer(&mut x, true);
    let later = now(&x) + 1;
    assert_eq!(turn(&mut x, later, true), (true, None));
    assert_eq!(origin(&x)[1], 100.);
    notch(&mut x, 1.);
    assert_eq!(origin(&x)[1], 200.);
    press(&mut x, "PageDown");
    assert_eq!(origin(&x)[1], 500.);
}

/// The keys that go far are as hard to follow as the wheel. Those of a line repeat too quickly for a way.
#[test]
fn the_keys_that_go_far_take_the_same_way() {
    let tmp = Folder::new();
    let (mut x, _) = long(&tmp, LONG, 1.);
    let mut from = 0.;
    for (name, to) in [
        ("PageDown", 300.),
        (" ", 600.),
        ("PageUp", 300.),
        ("End", 2700.),
        ("Home", 0.),
    ] {
        press(&mut x, name);
        assert_eq!(origin(&x)[1], from, "{name}");
        let start = now(&x);
        turn(&mut x, start + 30, true);
        let at = origin(&x)[1];
        assert!(f32::min(from, to) < at && at < f32::max(from, to), "{name}");
        turn(&mut x, start + 200, true);
        assert_eq!(origin(&x)[1], to, "{name}");
        from = to;
    }
    press(&mut x, "ArrowDown");
    assert_eq!(origin(&x)[1], 40.);
    // Two pages in quick succession are two pages.
    press(&mut x, "PageDown");
    press(&mut x, "PageDown");
    arrive(&mut x);
    assert_eq!(origin(&x)[1], 640.);
}

/// What is pressed is what was seen there. The page may not slide away under the button.
#[test]
fn a_press_stops_the_page_where_it_is() {
    let tmp = Folder::new();
    let (mut x, _) = long(&tmp, LONG, 1.);
    let start = notch(&mut x, 1.);
    turn(&mut x, start + 40, true);
    let at = origin(&x);
    assert!(at[1] > 0. && at[1] < 100.);
    let place = seen(&x, 100., 100.);
    click(&mut x, place);
    assert_eq!(x.html.link.as_deref(), Some("https://wide.test/"));
    x.surfaces.menu = None;
    turn(&mut x, start + 200, true);
    assert_eq!(origin(&x), at);
}

/// A finger is a press as well. If the page went on below it, the finger would lift from something else, and that is no
/// tap.
#[test]
fn a_tap_stops_the_page_and_still_counts() {
    let tmp = Folder::new();
    let (mut x, _) = long(&tmp, LONG, 1.);
    let start = notch(&mut x, 1.);
    turn(&mut x, start + 40, true);
    let at = origin(&x);
    assert!(at[1] > 0. && at[1] < 100.);
    let place = seen(&x, 100., 100.);
    assert!(x.html_pointer(&touch(place, TouchPhase::Started), 0));
    turn(&mut x, start + 200, true);
    assert_eq!(origin(&x), at);
    assert!(x.html_pointer(&touch(place, TouchPhase::Ended), 10));
    assert_eq!(x.html.link.as_deref(), Some("https://wide.test/"));
}

/// Who goes to a link with the keys wants to see it. The way that was begun before would lead past it.
#[test]
fn a_link_that_gets_the_focus_on_the_way_stays_in_the_window() {
    let tmp = Folder::new();
    let html = "<body style='margin:0;font:20px/20px x'><div style='height:100px'></div>
        <a href='https://near.test/'>Near</a><div style='height:3000px'></div>";
    let (mut x, _) = long(&tmp, html, 1.);
    let start = notch(&mut x, 5.);
    press(&mut x, "Tab");
    turn(&mut x, start + 200, true);
    assert_eq!(origin(&x)[1], 0.);
}

/// The bar shows how long a page is, also to who has no wheel. The page below it hears nothing of the mouse.
#[test]
fn the_bar_is_dragged_from_end_to_end() {
    let tmp = Folder::new();
    for scale in [1., 1.5, 2.] {
        let (mut x, _) = long(&tmp, LONG, scale);
        let thumb = bar(&x).unwrap().thumb;
        assert_eq!((thumb.y, thumb.height), (0., 30.));
        let edge = f64::from(thumb.x + thumb.width / 2.);
        let on = seen(&x, edge, 10.);
        moved(&mut x, on);
        assert!(!x.html_hover(), "the link below is not meant");
        assert!(x.html_pointer(&mouse(ElementState::Pressed), 1));
        // Also far beside the bar and below the window it is held.
        let half = seen(&x, 200., 10. + 135.);
        moved(&mut x, half);
        assert!((origin(&x)[1] - 1350.).abs() < 0.1, "{:?}", origin(&x));
        let below = seen(&x, 900., 2000.);
        moved(&mut x, below);
        assert_eq!(origin(&x)[1], 2700.);
        let above = seen(&x, edge, -50.);
        moved(&mut x, above);
        assert_eq!(origin(&x)[1], 0.);
        assert!(x.html_pointer(&mouse(ElementState::Released), 2));
        moved(&mut x, half);
        assert_eq!(origin(&x)[1], 0., "nobody holds it now");
        assert!(x.html.link.is_none());
        // Beside the thumb it goes a page.
        let foot = seen(&x, edge, 290.);
        click_bar(&mut x, foot);
        assert_eq!(origin(&x)[1], 300.);
        let top = seen(&x, edge, 1.);
        click_bar(&mut x, top);
        assert_eq!(origin(&x)[1], 0.);
        assert!(x.html.link.is_none());
    }
}

/// A hand over the bar would promise that a press there presses the button below it.
#[test]
fn a_button_below_the_bar_shows_no_hand() {
    let tmp = Folder::new();
    let html = "<body style='margin:0'><button style='display:block;width:100%;height:3000px'>Wide</button>";
    let (mut x, _) = long(&tmp, html, 1.);
    for (left, hand) in [(300., true), (635., false)] {
        let at = seen(&x, left, 100.);
        moved(&mut x, at);
        assert_eq!(x.html_hover(), hand, "{left}");
    }
}

fn click_bar(x: &mut Xiu<()>, at: (f64, f64)) {
    x.widget_pointer.point = Some(at);
    assert!(x.html_pointer(&mouse(ElementState::Pressed), 1));
    x.html_pointer(&mouse(ElementState::Released), 2);
    arrive(x);
}

/// A press that ends elsewhere, in a menu or in another window, would leave the bar on the mouse.
#[test]
fn the_bar_is_let_go_when_the_page_is_not_in_front() {
    let tmp = Folder::new();
    let (mut x, _) = long(&tmp, LONG, 1.);
    let on = seen(&x, 635., 10.);
    x.widget_pointer.point = Some(on);
    assert!(x.html_pointer(&mouse(ElementState::Pressed), 1));
    x.cancel_html_press();
    let below = seen(&x, 635., 200.);
    moved(&mut x, below);
    assert_eq!(origin(&x)[1], 0.);
}

/// The thumb is where the mouse took it. If the page went on, it would slide away from the mouse.
#[test]
fn a_thumb_that_is_taken_on_the_way_stays_below_the_mouse() {
    let tmp = Folder::new();
    let (mut x, _) = long(&tmp, LONG, 1.);
    let start = notch(&mut x, 9.);
    turn(&mut x, start + 40, true);
    let at = origin(&x);
    assert!(at[1] > 0. && at[1] < 900.);
    let thumb = bar(&x).unwrap().thumb;
    let on = seen(&x, 635., f64::from(thumb.y + thumb.height / 2.));
    x.widget_pointer.point = Some(on);
    assert!(x.html_pointer(&mouse(ElementState::Pressed), 1));
    turn(&mut x, start + 200, true);
    assert_eq!(origin(&x), at);
}

/// A page can end while its bar is held. The next page may not follow the mouse for that.
#[test]
fn the_bar_of_a_page_that_is_gone_is_not_held() {
    let tmp = Folder::new();
    let (mut x, _) = long(&tmp, LONG, 1.);
    x.widget_pointer.point = Some(seen(&x, 635., 10.));
    assert!(x.html_pointer(&mouse(ElementState::Pressed), 1));
    let below = seen(&x, 635., 200.);
    let page = x.html.source.take();
    moved(&mut x, below);
    x.html.source = page;
    moved(&mut x, below);
    assert_eq!(origin(&x)[1], 0.);
}

/// The site decides how it looks, and a page that is all to be seen needs no bar. Its links reach to the edge then.
#[test]
fn a_page_without_a_bar_has_its_edge_for_itself() {
    let tmp = Folder::new();
    let hidden = format!("<style>html {{scrollbar-width:none}}</style>{LONG}");
    let short = LONG.replace("3000", "300");
    for (html, high) in [(&hidden, true), (&short, false)] {
        let (mut x, _) = long(&tmp, html, 1.);
        assert_eq!(bar(&x), None);
        let edge = seen(&x, 634., 100.);
        click(&mut x, edge);
        assert_eq!(x.html.link.as_deref(), Some("https://wide.test/"));
        x.surfaces.menu = None;
        x.follow_overlay();
        x.widget_pointer.point = Some(edge);
        notch(&mut x, 1.);
        arrive(&mut x);
        assert_eq!(origin(&x)[1] > 0., high);
    }
}
