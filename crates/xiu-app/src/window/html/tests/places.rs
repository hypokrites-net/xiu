//! Boxes that the window holds while the page scrolls, and pages that move.
use super::*;
use crate::page::reading::Piece;
use crate::window::os::VisualPreferences;
use lhtml_engine::display_list::{DisplayItem, Rect};

const BAR: &str = "position:fixed;left:0;width:640px;height:40px;background:white";

/// Lines of 20 pixels with a link each, before and after a bar at the foot of the window.
fn lines(before: usize, after: usize, bar: &str) -> String {
    let line = |n| format!("<a style='display:block' href='https://line{n}.test/'>Line {n}</a>");
    let lines = |from, to| (from..to).map(line).collect::<String>();
    format!(
        "<body style='margin:0;font:20px/20px x'>{}<div style='{BAR};bottom:0'>{bar}</div>{}",
        lines(0, before),
        lines(before, before + after)
    )
}

/// Where a click at a place in the window leads.
fn led(x: &mut Xiu<()>, left: f64, top: f64) -> Option<String> {
    let at = seen(x, left, top);
    click(x, at);
    let link = x.html.link.take();
    x.surfaces.menu = None;
    x.follow_overlay();
    link
}

fn scroll(x: &mut Xiu<()>, lines: f32) {
    x.widget_pointer.point = Some(seen(x, 5., 5.));
    let far = -40. * f64::from(lines) * x.pointer.layout().scale;
    let far = PhysicalPosition::new(0., far);
    assert!(x.html_wheel(MouseScrollDelta::PixelDelta(far)));
    assert_eq!(origin(x), [0., 40. * lines]);
}

/// What is drawn between the marks of the fixed box, after the first item.
fn held(x: &Xiu<()>) -> Vec<Rect> {
    let mut page = x.html.source.as_ref().unwrap().lock().unwrap();
    let list = page.parts().0;
    assert_eq!(list.validate(), Ok(()));
    let mut open = false;
    let mut found = Vec::new();
    for item in &list.items {
        match item {
            DisplayItem::PushFixed { .. } => open = true,
            DisplayItem::PopFixed => open = false,
            DisplayItem::Border { rect, .. } | DisplayItem::Rect { rect, .. } if open => {
                found.push(*rect);
            }
            _ => {}
        }
    }
    found
}

#[test]
fn a_fixed_bar_is_clicked_where_it_stays_and_the_page_everywhere_else() {
    let tmp = Folder::new();
    // The bar lies over lines that come before it in the document, or after it.
    for (scale, before) in [(1., 20), (1.5, 0), (2., 20), (1., 0)] {
        let html = lines(before, 100 - before, "<a href='https://bar.test/'>Bar</a>");
        let mut x = window(&tmp, &html, scale);
        for (at, line) in [(0., 0), (5., 10), (10., 20)] {
            x.html_send(Command::Scroll(Motion::Top));
            if at > 0. {
                scroll(&mut x, at);
            }
            let bar = led(&mut x, 5., 270.);
            assert_eq!(bar.as_deref(), Some("https://bar.test/"), "{at}");
            // Every line above the bar, also the two where the engine has the bar.
            for row in 0..13 {
                let link = led(&mut x, 5., 10. + 20. * f64::from(row));
                let wanted = format!("https://line{}.test/", line + row);
                assert_eq!(link, Some(wanted), "scale {scale}, scrolled {at}");
            }
            assert_eq!(origin(&x), [0., 40. * at]);
            // The mouse shows a link on every line, also where the display list has the bar.
            for top in [30., 80.] {
                let place = seen(&x, 5., top);
                moved(&mut x, place);
                assert!(x.html_hover(), "{at} {top}");
            }
            let on_bar = seen(&x, 5., 270.);
            moved(&mut x, on_bar);
            assert!(x.html_hover());
            let next = seen(&x, 25., 270.);
            moved(&mut x, next);
            assert!(x.html_hover());
            // A long tap is no click.
            assert!(x.html_pointer(&touch(on_bar, TouchPhase::Started), 0));
            assert!(x.html_pointer(&touch(on_bar, TouchPhase::Ended), 600));
            assert!(x.html.link.is_none());
            let beside = seen(&x, 300., 270.);
            moved(&mut x, beside);
            assert!(!x.html_hover());
        }
    }
}

#[test]
fn controls_of_a_fixed_bar_are_found_where_they_are_seen() {
    let tmp = Folder::new();
    let html = "<body style='margin:0;font:20px/20px x'>
        <div style='position:fixed;left:0;bottom:0;width:640px;height:40px'>
        <input type=checkbox aria-label=Bar style='margin:0;width:40px;height:40px'></div>
        <div style='height:260px'></div>
        <input type=checkbox aria-label=Page style='margin:0;width:40px;height:40px;display:block'>
        <div style='height:900px'></div>";
    let mut x = window(&tmp, html, 1.);
    scroll(&mut x, 3.);
    let on = |x: &Xiu<()>| -> Vec<_> {
        let checked = |r: AccessibleRegion| (r.selected == Some(true)).then_some(r.name);
        // The engine lists what is painted last at the end.
        let mut names: Vec<_> = regions(x).into_iter().filter_map(checked).collect();
        names.sort();
        names
    };
    // Both have the same place on the page.
    let (bar, page) = (seen(&x, 20., 280.), seen(&x, 20., 160.));
    click(&mut x, page);
    assert_eq!(on(&x), ["Page"]);
    click(&mut x, bar);
    assert_eq!(on(&x), ["Bar", "Page"]);
    // A finger does the same, and what has the focus is not scrolled to.
    for at in [page, bar] {
        assert!(x.html_pointer(&touch(at, TouchPhase::Started), 0));
        assert!(x.html_pointer(&touch(at, TouchPhase::Ended), 10));
    }
    assert!(on(&x).is_empty());
    let node = |name: &str| regions(&x).iter().find(|r| r.name == name).unwrap().node;
    let (bar, page) = (node("Bar"), node("Page"));
    x.html_send(Command::Activate(bar));
    assert_eq!(on(&x), ["Bar"]);
    assert!((origin(&x)[1] - 120.).abs() < 0.01);
    x.html_send(Command::Activate(page));
    assert_eq!(on(&x), ["Bar", "Page"]);
}

#[test]
fn a_label_of_a_fixed_bar_reaches_its_field_over_the_text_of_the_page() {
    let tmp = Folder::new();
    let bar = "<label for=on>Name</label><input type=checkbox id=on aria-label=On>";
    let mut x = window(&tmp, &lines(0, 100, bar), 1.);
    scroll(&mut x, 5.);
    let label = seen(&x, 5., 270.);
    click(&mut x, label);
    let on = regions(&x).into_iter().find(|r| r.name == "On").unwrap();
    assert_eq!(on.selected, Some(true));
    assert!(x.html.link.is_none());
}

/// Pages give a box another look so: the label's own picture lies over it. A reader presses the box
/// all the same, but not one that something else covers.
#[test]
fn a_reader_presses_a_box_under_the_picture_of_its_label() {
    let tmp = Folder::new();
    let row = |label: &str, id: &str, cover: &str| {
        format!(
            "<div style='position:relative;height:40px'>{label}<input type=checkbox id={id}
            aria-label={id} style='margin:0;width:20px;height:20px;opacity:0'>{cover}"
        )
    };
    let over = "style='position:absolute;left:0;top:0;width:30px;height:30px;background:#ccc'";
    let html = format!(
        "<body style='margin:0'>{}{}{}",
        row(
            "<label><input type=hidden>",
            "In",
            &format!("<span {over}></span></label></div>")
        ),
        row(
            "",
            "Named",
            &format!("<label for=Named {over}></label></div>")
        ),
        row("", "Covered", &format!("<div {over}></div></div>")),
    );
    let mut x = window(&tmp, &html, 1.);
    for (name, pressed) in [("In", true), ("Named", true), ("Covered", false)] {
        let of = |x: &Xiu<()>| regions(x).into_iter().find(|r| r.name == name).unwrap();
        let own = of(&x);
        let middle = [
            own.bounds.x + own.bounds.width / 2.,
            own.bounds.y + own.bounds.height / 2.,
        ];
        let page = x.html.source.as_ref().unwrap();
        let hit = page.lock().unwrap().hit(middle);
        assert_eq!(hit, pressed.then_some(own.node), "{name}");
        // the picture is larger than the box
        let beside = [middle[0] + 15., middle[1]];
        assert_eq!(page.lock().unwrap().hit(beside), None, "{name}");
        x.html_send(Command::Activate(own.node));
        assert_eq!(of(&x).selected, Some(pressed), "{name}");
    }
}

/// The engine lists the bar last, for it lies over the button. A reader hears the page in order.
#[test]
fn what_lies_over_the_page_is_still_read_in_the_order_of_the_document() {
    let tmp = Folder::new();
    let html = format!(
        "<body style='margin:0'><div style='{BAR};top:0'><button>First</button></div>
        <button style='display:block;width:300px;height:40px'>Second</button><p>Then text</p>"
    );
    let x = window(&tmp, &html, 1.);
    let listed: Vec<_> = regions(&x).into_iter().map(|r| r.name).collect();
    assert_eq!(listed, ["Second", "First"]);
    let page = x.html.source.as_ref().unwrap().lock().unwrap();
    let name = |node| page.regions().iter().find(|r| r.node == node).unwrap();
    let read: Vec<_> = page
        .pieces()
        .into_iter()
        .map(|piece| match piece {
            Piece::Region { node, .. } => name(node).name.clone(),
            Piece::Link { name, .. } => name,
            Piece::Text { text, .. } => text,
        })
        .collect();
    assert_eq!(read, ["First", "Second", "Then text"]);
}

#[test]
fn the_focus_on_a_box_that_hangs_out_of_the_window_does_not_scroll() {
    let tmp = Folder::new();
    let html = "<body style='margin:0'><div style='height:900px'></div>
        <button style='position:fixed;left:0;bottom:-20px;height:40px'>Low</button>";
    let mut x = window(&tmp, html, 1.);
    scroll(&mut x, 3.);
    press(&mut x, "Tab");
    assert_eq!(focused(&x), "Low");
    assert!((origin(&x)[1] - 120.).abs() < 0.01);
}

#[test]
fn a_tap_on_a_fixed_bar_leaves_nothing_pressed_under_it() {
    let tmp = Folder::new();
    let bar = "<style>a:active {background:rgb(9,8,7)}</style><a href='https://bar.test/'>Bar</a>";
    let mut x = window(&tmp, &lines(0, 100, bar), 1.);
    let pressed = |x: &Xiu<()>| {
        let mut page = x.html.source.as_ref().unwrap().lock().unwrap();
        let items = &page.parts().0.items;
        items
            .iter()
            .any(|i| matches!(i, DisplayItem::Rect { color, .. } if color.r == 9))
    };
    let at = seen(&x, 5., 270.);
    assert!(x.html_pointer(&touch(at, TouchPhase::Started), 0));
    assert!(pressed(&x));
    assert!(x.html_pointer(&touch(at, TouchPhase::Ended), 10));
    assert_eq!(x.html.link.as_deref(), Some("https://bar.test/"));
    assert!(!pressed(&x));
}

#[test]
fn a_menu_of_a_fixed_bar_is_used_where_it_opens() {
    let tmp = Folder::new();
    let menu = "<lm-menu title=Tools><lm-item value=a>First</lm-item></lm-menu>";
    // Scrolled a little, the menu lies over the bar as it is seen.
    for (before, lines_down) in [(0, 5.), (20, 5.), (0, 0.25), (20, 0.25)] {
        let html = lines(before, 100 - before, menu);
        let mut x = window(&tmp, &html, 1.);
        scroll(&mut x, lines_down);
        let top = 40. * lines_down;
        let open = |x: &Xiu<()>| regions(x).into_iter().find(|r| r.name == "First");
        let button = seen(&x, 20., 270.);
        click(&mut x, button);
        let item = open(&x).expect("the menu is open").bounds;
        assert!((top..top + 300.).contains(&item.y), "{item:?}");
        let page = x.html.source.clone().unwrap();
        let node = open(&x).unwrap().node;
        assert_eq!(page.lock().unwrap().shown(node, item), item);
        // It opens at the bar as it is seen, not where the bar is on the page.
        assert!(item.y + item.height > top + 260., "{item:?}");
        let at = seen(&x, f64::from(item.x) + 5., f64::from(item.y - top) + 5.);
        click(&mut x, at);
        assert!(open(&x).is_none() && x.html.link.is_none());
        assert_eq!(focused(&x), "Tools");
        assert_eq!(origin(&x), [0., top]);
    }
}

#[test]
fn the_outline_and_the_caret_stay_with_a_field_of_a_fixed_bar() {
    let tmp = Folder::new();
    let html = lines(1, 80, "<input value=ab style='font:20px/20px x'>");
    let mut x = window(&tmp, &html, 1.);
    scroll(&mut x, 5.);
    let before = held(&x).len();
    let field = seen(&x, 20., 270.);
    click(&mut x, field);
    let box_ = regions(&x).into_iter().find(|r| r.focused).unwrap().bounds;
    let now = held(&x);
    assert_eq!(now.len(), before + 2);
    let [.., caret, outline] = now[..] else {
        panic!("no outline")
    };
    assert_eq!((caret.width, outline), (1., box_));
    assert!(box_.y < 300.);
    // An input method opens beside it, in the window.
    let page = x.html.source.as_ref().unwrap().lock().unwrap();
    assert_eq!(page.caret().unwrap().y, caret.y + 200.);
    drop(page);
    assert_eq!(origin(&x), [0., 200.]);
}

#[test]
fn text_of_a_fixed_bar_is_selected_where_it_is_seen() {
    let tmp = Folder::new();
    let html = lines(0, 80, "One two").replace("href", "title");
    let mut x = window(&tmp, &html, 1.);
    scroll(&mut x, 5.);
    // The fixed font has square letters of 20 pixels.
    let (from, to) = (seen(&x, 81., 270.), seen(&x, 159., 270.));
    drag(&mut x, from, to);
    assert_eq!(copied(&mut x).unwrap(), "two");
    // Where the engine has the bar there is a line of the page.
    let (from, to) = (seen(&x, 6., 70.), seen(&x, 159., 70.));
    drag(&mut x, from, to);
    assert_eq!(copied(&mut x).unwrap(), "Line 13");
}

#[test]
fn a_fragment_in_a_fixed_bar_does_not_scroll() {
    let tmp = Folder::new();
    let html = lines(20, 80, "<b id=here>Bar</b><a href='#here'>Go</a>");
    let mut x = window(&tmp, &html, 1.);
    scroll(&mut x, 5.);
    let go = seen(&x, 65., 270.);
    click(&mut x, go);
    assert_eq!(origin(&x), [0., 200.]);
}

fn opacity(x: &Xiu<()>) -> f32 {
    let mut page = x.html.source.as_ref().unwrap().lock().unwrap();
    let items = page.parts().0.items.iter();
    let layers = items.filter_map(|i| match i {
        DisplayItem::PushStackingContext { opacity, .. } => Some(*opacity),
        _ => None,
    });
    layers.fold(1., f32::min)
}

fn open(x: &mut Xiu<()>, path: &std::path::Path, reduced_motion: bool) {
    prefer(x, reduced_motion);
    x.open_html(path.into());
    finish(x);
}

pub(super) fn prefer(x: &mut Xiu<()>, reduced_motion: bool) {
    let events = WakeSender::new((), |_, _: UserEvent| true);
    let wanted = VisualPreferences {
        reduced_motion,
        ..Default::default()
    };
    x.visuals.publish(wanted, &events);
}

/// One turn of the window's loop: whether it draws, and when it wakes for the page.
pub(super) fn turn(x: &mut Xiu<()>, now: u64, seen: bool) -> (bool, Option<u64>) {
    let mut deadline = None;
    (x.move_html(now, seen, &mut deadline), deadline)
}

const FADE: &str = "<style>@keyframes in {from {opacity:0} to {opacity:1}}
    p {animation:in 1s linear forwards}
    @media (prefers-reduced-motion: reduce) {b {display:none}}</style>
    <p>Slowly</p><b>Moving</b>";

#[test]
fn a_page_fades_in_while_it_is_seen_and_then_rests() {
    let tmp = Folder::new();
    let mut x = window(&tmp, "<p>", 1.);
    open(&mut x, &tmp.page(FADE), false);
    assert_eq!((opacity(&x), texts(&x).as_str()), (0., "Moving|Slowly"));
    // Its time starts when it is first seen.
    assert_eq!(turn(&mut x, 4000, false), (false, None));
    assert_eq!(turn(&mut x, 5000, true), (false, Some(5016)));
    assert_eq!(turn(&mut x, 5010, true), (false, Some(5016)));
    assert_eq!(turn(&mut x, 5250, true), (true, Some(5266)));
    assert_eq!(opacity(&x), 0.25);
    let mut sooner = Some(5255);
    x.move_html(5251, true, &mut sooner);
    assert_eq!(sooner, Some(5255));
    // It goes on unseen, without a drawing.
    x.shell.as_mut().unwrap().set_overlay(true);
    assert_eq!(turn(&mut x, 5400, true), (false, None));
    x.shell.as_mut().unwrap().set_overlay(false);
    assert_eq!(turn(&mut x, 5750, true), (true, Some(5766)));
    assert_eq!(opacity(&x), 0.75);
    assert_eq!(turn(&mut x, 6100, true), (true, None));
    assert_eq!(opacity(&x), 1.);
    assert_eq!(turn(&mut x, 7000, true), (false, None));
}

#[test]
fn with_less_motion_a_page_is_a_still_also_when_that_is_asked_later() {
    let tmp = Folder::new();
    let mut x = window(&tmp, "<p>", 1.);
    open(&mut x, &tmp.page(FADE), true);
    let still = (1., "Slowly".to_string());
    assert_eq!((opacity(&x), texts(&x)), still);
    assert_eq!(turn(&mut x, 5000, true), (false, None));
    prefer(&mut x, false);
    assert_eq!(turn(&mut x, 6000, true), (true, Some(6016)));
    assert_eq!((opacity(&x), texts(&x).as_str()), (0., "Moving|Slowly"));
    // A new size of the window changes nothing about it.
    let page = x.html.source.clone().unwrap();
    page.lock().unwrap().layout([500., 200.], 2.).unwrap();
    assert_eq!(texts(&x), "Moving|Slowly");
    assert!(turn(&mut x, 6500, true).0);
    assert_eq!(opacity(&x), 0.5);
    prefer(&mut x, true);
    assert_eq!(turn(&mut x, 6600, true), (true, None));
    assert_eq!((opacity(&x), texts(&x)), still);
    // Wanted again, it starts anew.
    prefer(&mut x, false);
    assert_eq!(turn(&mut x, 9000, true), (true, Some(9016)));
    assert_eq!(opacity(&x), 0.);
}

#[test]
fn a_part_that_a_link_shows_fades_in_from_now() {
    let tmp = Folder::new();
    let mut x = window(&tmp, "<p>", 1.);
    let html = "<style>section {display:none} section:target {display:block}</style>
        <a href='#two'>Go</a><section id=two data-transition=fade>Two</section>";
    open(&mut x, &tmp.page(html), false);
    assert_eq!(turn(&mut x, 0, true), (false, None));

    x.started -= std::time::Duration::from_secs(9);
    press(&mut x, "Tab");
    press(&mut x, "Enter");
    assert!(texts(&x).contains("Two"));
    assert_eq!(opacity(&x), 0.);
    let now = x.started.elapsed().as_millis() as u64;
    let (_, next) = turn(&mut x, now, true);
    assert!(next.is_some_and(|at| at > now), "{next:?} after {now}");
    turn(&mut x, now + 5000, true);
    assert_eq!(opacity(&x), 1.);
}
