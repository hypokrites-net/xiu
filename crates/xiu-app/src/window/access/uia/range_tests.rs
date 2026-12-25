use super::*;
use crate::window::access::surface_tests::{
    range_tests::{apply, fields},
    show_at,
};
use windows_sys::Win32::Foundation::S_FALSE;

fn found(all: &Held, needle: &str) -> Held {
    let s = wide(needle);
    ask!(all, RangeTable.find(s.as_ptr(), 0, 0))
        .unwrap()
        .unwrap()
}

#[test]
fn fields_select_and_collapse_and_report_each_visible_cluster() {
    fields(|x, scale| {
        let (window, desk) = asked(x);
        show_at(x, scale);
        desk.take();
        let field = ask!(window, RootTable.focused()).unwrap().unwrap();
        let all = ask!(field, TextTable.document()).unwrap().unwrap();
        for (label, width) in [("界", 2.), ("e\u{301}", 1.), ("👩‍💻", 2.)] {
            let item = found(&all, label);
            let List::Real(place) = ask!(item, RangeTable.bounds()).unwrap() else {
                panic!()
            };
            assert_eq!(&place[2..], &[8. * width * scale, 16. * scale]);
            let point = win::UiaPoint {
                x: place[0] + place[2] - 1.,
                y: place[1] + 1.,
            };
            let hit = ask!(field, TextTable.from_point(point)).unwrap().unwrap();
            assert_eq!(tell!(hit, RangeTable.expand(win::TextUnit_Character)), S_OK);
            assert_eq!(words(&hit), label);
        }
        assert_eq!(tell!(all, RangeTable.add()), S_OK);
        apply(x);
        show_at(x, scale);
        let events = desk.take();
        assert_eq!(
            events.iter().filter(|e| e.ends_with(": caret")).count(),
            1,
            "{events:?}"
        );
        let item = found(&all, "界");
        assert_eq!(tell!(item, RangeTable.add()), INVALID_OPERATION);
        assert_eq!(tell!(all, RangeTable.remove()), S_OK);
        apply(x);
        show_at(x, scale);
        assert_eq!(tell!(item, RangeTable.select()), S_OK);
        apply(x);
        show_at(x, scale);
        assert_eq!(
            words(&ranges(ask!(field, TextTable.selection()).unwrap())[0]),
            "界"
        );
        assert_eq!(
            tell!(item, RangeTable.set_end(1, item.as_theirs(), 0)),
            S_OK
        );
        assert_eq!(tell!(item, RangeTable.select()), S_OK);
        apply(x);
        show_at(x, scale);
        let t = tree(x);
        let line = t.get(t.focus.unwrap()).unwrap().line.as_ref().unwrap();
        assert_eq!(line.selection, 1..1);
        assert_eq!(line.caret, 1);
        let id = t.focus.unwrap();
        let long = format!("{}界", "a".repeat(98));
        x.access_step(0, id, Action::SetValue(long.clone()));
        show_at(x, scale);
        let visible = ranges(ask!(field, TextTable.visible()).unwrap());
        let seen = words(&visible[0]);
        assert!(seen.ends_with("界"));
        if t.get(id).unwrap().name != "Command line" {
            assert!(seen.len() < long.len());
        } else {
            assert_eq!(seen, long);
        }
    })
}

#[test]
fn a_retained_terminal_range_selects_and_reveals_its_own_history() {
    let (mut x, h, window, _desk) = read();
    let doc = ask!(window, RootTable.focused()).unwrap().unwrap();
    let all = ask!(doc, TextTable.document()).unwrap().unwrap();
    let first = found(&all, "front");
    feed(&h[1], &mut x, &b"\r\nother".repeat(40));
    show(&mut x);
    assert_eq!(tell!(first, RangeTable.select()), S_OK);
    apply(&mut x);
    let state = x.surfaces.tabs.as_ref().unwrap().state.clone();
    assert_eq!(
        state.with(|s| s.term.selection_text()).as_deref(),
        Some("front")
    );
    assert_eq!(tell!(first, RangeTable.into_view(1)), S_OK);
    apply(&mut x);
    show(&mut x);
    assert!(words(&all).starts_with("front"));
    assert_eq!(tell!(first, RangeTable.remove()), S_OK);
    apply(&mut x);
    assert!(state.with(|s| s.term.selection().is_none()));
    assert_eq!(
        tell!(first, RangeTable.set_end(1, first.as_theirs(), 0)),
        S_OK
    );
    assert_eq!(tell!(first, RangeTable.select()), S_FALSE);
    apply(&mut x);
    x.open_menu();
    show(&mut x);
    assert_eq!(tell!(first, RangeTable.select()), INVALID_OPERATION);
    assert!(waiting(&mut x).is_empty());
}

#[test]
fn selection_across_a_soft_wrap_copies_like_a_drag_and_never_moves_the_cursor() {
    use crate::window::access::surface_tests::range_tests::{like_drag, wrapped};
    let (mut x, h, window, desk) = read();
    let target = wrapped(&mut x, &h[1]);
    let doc = ask!(window, RootTable.focused()).unwrap().unwrap();
    let all = ask!(doc, TextTable.document()).unwrap().unwrap();
    let range = found(&all, &target);
    let state = x.surfaces.tabs.as_ref().unwrap().state.clone();
    let cursor = state.with(|s| *s.term.cursor());
    desk.take();
    assert_eq!(tell!(range, RangeTable.add()), S_OK);
    assert!(state.with(|s| s.term.selection().is_none()));
    apply(&mut x);
    show(&mut x);
    assert_eq!(desk.take(), ["Document two: caret"]);
    show(&mut x);
    assert!(desk.take().is_empty());
    like_drag(&mut x, &target);
    let mut active = 0;
    let caret = ask!(doc, TextTable.caret(flag(&mut active)))
        .unwrap()
        .unwrap();
    assert_eq!(tell!(caret, RangeTable.select()), S_FALSE);
    apply(&mut x);
    assert!(state.with(|s| s.term.selection().is_none()));
    assert_eq!(state.with(|s| *s.term.cursor()), cursor);
    feed(&h[1], &mut x, b"\x1b[H\x1b[Jchanged");
    show(&mut x);
    assert_eq!(tell!(range, RangeTable.select()), INVALID_OPERATION);
    assert!(waiting(&mut x).is_empty());
}

#[test]
fn a_range_stays_on_its_row_while_output_scrolls() {
    let (mut x, h, window, _desk) = read();
    let state = x.surfaces.tabs.as_ref().unwrap().state.clone();
    let rows = state.with(|s| s.term.rows());
    let text = format!("\x1b[2J\x1b[H{}mark", "same\r\n".repeat(rows - 1));
    feed(&h[1], &mut x, text.as_bytes());
    show(&mut x);
    let doc = ask!(window, RootTable.focused()).unwrap().unwrap();
    let all = ask!(doc, TextTable.document()).unwrap().unwrap();
    let mark = found(&all, "mark");
    feed(&h[1], &mut x, b"\r\nsame\r\nsame");
    show(&mut x);
    assert_eq!(words(&mark), "mark");
}
