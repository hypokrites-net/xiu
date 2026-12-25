use super::*;
use crate::window::access::act::Step;
use crate::window::access::surface_tests::{
    range_tests::{apply, fields},
    show_at,
};

fn action(x: &mut Ui, method: &str, sig: &str, args: &[i32]) -> bool {
    let link = x.access_link();
    let t = link.tree().unwrap();
    let v = View {
        app: &app(),
        tree: &t,
        origin: None,
        link: &link,
    };
    let a = request(&v, t.focus.unwrap(), TEXT, method, sig, args);
    assert_eq!(a.signature, "b");
    a.cursor().u().unwrap() != 0
}

#[test]
fn every_editor_answers_over_the_bus_in_scalars() {
    fields(|x, scale| {
        let link = x.access_link();
        link.connect();
        show_at(x, scale);
        let t = link.tree().unwrap();
        let id = t.focus.unwrap();
        let v = View {
            app: &app(),
            tree: &t,
            origin: None,
            link: &link,
        };
        for (at, first, width) in [(1, 1, 2), (3, 2, 1), (5, 4, 2)] {
            let rect = request(&v, id, TEXT, "GetCharacterExtents", "iu", &[at, 1]);
            let mut c = rect.cursor();
            let (l, y, w, h) = (
                c.i().unwrap(),
                c.i().unwrap(),
                c.i().unwrap(),
                c.i().unwrap(),
            );
            assert_eq!((w, h), ((8. * scale) as i32 * width, (16. * scale) as i32));
            assert_eq!(
                request(
                    &v,
                    id,
                    TEXT,
                    "GetOffsetAtPoint",
                    "iiu",
                    &[l + w - 1, y + 1, 1]
                )
                .cursor()
                .i()
                .unwrap(),
                first
            );
        }
        assert!(!action(x, "SetCaretOffset", "i", &[3]));
        assert!(!action(x, "SetSelection", "iii", &[1, 0, 1]));
        assert!(!action(x, "AddSelection", "ii", &[5, 1]));
        assert!(action(x, "AddSelection", "ii", &[0, -1]));
        apply(x);
        show_at(x, scale);
        let now = tree(x);
        assert_eq!(now.get(id).unwrap().line.as_ref().unwrap().selection, 0..8);
        let after = View { tree: &now, ..v };
        let events = after.signals(Some(&t), &x.surfaces.access.take_changes(), &[]);
        assert_eq!(
            events
                .iter()
                .filter(|m| m.member == "TextSelectionChanged" && m.path == path(id))
                .count(),
            1
        );
        assert!(action(x, "SetSelection", "iii", &[0, 4, 7]));
        apply(x);
        show_at(x, scale);
        assert_eq!(
            tree(x).get(id).unwrap().line.as_ref().unwrap().selection,
            4..7
        );
        assert!(action(x, "RemoveSelection", "i", &[0]));
        apply(x);
        show_at(x, scale);
        assert!(action(x, "SetCaretOffset", "i", &[1]));
        apply(x);
        show_at(x, scale);
        assert_eq!(
            tree(x).get(id).unwrap().line.as_ref().unwrap().selection,
            1..1
        );
    });
}

#[test]
fn history_after_output_and_a_change_of_tab() {
    let (mut x, h) = named();
    let link = x.access_link();
    link.connect();
    show(&mut x);
    assert!(!action(&mut x, "SetCaretOffset", "i", &[1]));
    assert!(action(&mut x, "AddSelection", "ii", &[0, 5]));
    assert!(action(&mut x, "ScrollSubstringTo", "iiu", &[0, 5, 2]));
    feed(&h[1], &mut x, &b"\r\nnext".repeat(40));
    for (id, r) in x.surfaces.access.wake() {
        assert_eq!(x.access_step(0, id, r), Step::Done);
    }
    show(&mut x);
    let t = tree(&x);
    let s = &t.document().unwrap().text.as_ref().unwrap().content;
    assert!(s.text.starts_with("front"));
    assert_eq!(s.selection.first(), Some(&(0..5)));
    assert!(action(&mut x, "RemoveSelection", "i", &[0]));
    x.select_id(1);
    let (id, r) = x.surfaces.access.wake().pop_front().unwrap();
    assert_eq!(x.access_step(0, id, r), Step::Nothing);
}

#[test]
fn selection_through_a_wrap_survives_output_but_not_replacement() {
    use crate::window::access::surface_tests::range_tests::{like_drag, wrapped};
    let (mut x, h) = named();
    let link = x.access_link();
    link.connect();
    let target = wrapped(&mut x, &h[1]);
    let state = x.surfaces.tabs.as_ref().unwrap().state.clone();
    let start = state.with(|s| s.term.cols() as i32) - 2;
    assert!(action(&mut x, "AddSelection", "ii", &[start, start + 4]));
    feed(&h[1], &mut x, b" output");
    apply(&mut x);
    like_drag(&mut x, &target);
    show(&mut x);
    assert!(action(&mut x, "SetSelection", "iii", &[0, start, start]));
    apply(&mut x);
    assert!(state.with(|s| s.term.selection().is_none()));
    show(&mut x);
    assert!(action(&mut x, "AddSelection", "ii", &[start, start + 4]));
    feed(&h[1], &mut x, b"\x1b[H\x1b[Jchanged");
    let (id, request) = x.surfaces.access.wake().pop_front().unwrap();
    assert_eq!(x.access_step(0, id, request), Step::Nothing);
    assert!(state.with(|s| s.term.selection().is_none()));
    feed(&h[1], &mut x, b"\x1b[8mhidden\x1b[0m");
    show(&mut x);
    assert!(!action(&mut x, "AddSelection", "ii", &[0, -1]));
}
