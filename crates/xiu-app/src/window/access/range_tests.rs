use super::super::passage::Passage;
use super::super::tree::RangeOp;
use super::*;

pub(in crate::window::access) const SAMPLE: &str = "a界e\u{301}👩‍💻z";

pub(in crate::window::access) fn fields(mut test: impl FnMut(&mut Ui, f64)) {
    for scale in [1., 1.5, 2.] {
        for name in [
            "Command line",
            "URL or profile",
            "Name of the tab",
            "Find",
            "Font",
        ] {
            let (mut x, _h) = named();
            match name {
                "Command line" => x.select_id(ROOT),
                "URL or profile" => {
                    press(&mut x, "t", BOTH);
                }
                "Name of the tab" => x.ask_name(1),
                "Find" => x.open_find(),
                _ => {
                    x.open_preferences();
                    for k in ["Enter", "ArrowDown", "Enter"] {
                        press(&mut x, k, NONE);
                    }
                }
            }
            show_at(&mut x, scale);
            let t = tree(&x);
            let id = t.focus.unwrap();
            assert_eq!(
                t.get(id).unwrap().role,
                Role::Field,
                "{name}\n{}",
                t.as_text()
            );
            assert_eq!(
                x.access_step(0, id, Action::SetValue(SAMPLE.into())),
                Step::Done
            );
            show_at(&mut x, scale);
            assert_eq!(
                tree(&x).get(id).unwrap().value.as_deref(),
                Some(SAMPLE),
                "{name}"
            );
            test(&mut x, scale);
        }
    }
}

pub(in crate::window::access) fn apply(x: &mut Ui) {
    let mut queue = x.surfaces.access.wake();
    assert_eq!(queue.len(), 1);
    let (id, request) = queue.pop_front().unwrap();
    assert_eq!(x.access_step(0, id, request), Step::Done);
}

#[test]
fn retained_field_ranges_follow_a_unique_edit_and_refuse_ambiguity() {
    let mut x = root();
    let id = tree(&x).focus.unwrap();
    let set = |x: &mut Ui, text: &str| {
        assert_eq!(
            x.access_step(0, id, Action::SetValue(text.into())),
            Step::Done
        );
        show(x);
    };
    set(&mut x, "one cat");
    let t = tree(&x);
    let r = Passage::of(t.get(id).unwrap())
        .unwrap()
        .request(4..7, RangeOp::Select)
        .unwrap();
    let select = |x: &mut Ui| x.access_step(0, id, Action::TextRange(r.clone()));
    set(&mut x, "🐈 one cat");
    assert_eq!(select(&mut x), Step::Done);
    let shell = x.shell.as_ref().unwrap();
    assert_eq!(&shell.input().0[shell.input_selection()], "cat");
    set(&mut x, "cat one cat");
    assert_eq!(select(&mut x), Step::Nothing);
}

#[test]
fn hidden_glyphs_have_no_places_and_the_end_of_a_wrapped_input_is_on_its_row() {
    fields(|x, scale| {
        let t = tree(x);
        let id = t.focus.unwrap();
        let text = format!("{}界", "x".repeat(98));
        assert_eq!(x.access_step(0, id, Action::SetValue(text)), Step::Done);
        show_at(x, scale);
        let t = tree(x);
        let n = t.get(id).unwrap();
        let p = Passage::of(n).unwrap();
        let last = p.areas(&(98..99));
        assert_eq!(last.len(), 1, "{}", n.name);
        assert_eq!(last[0].1.0 - last[0].0.0, 16. * scale);
        if n.name == "Command line" {
            assert_eq!(p.areas(&(0..99)).len(), 2);
        } else {
            assert!(p.areas(&(0..1)).is_empty(), "{}", n.name);
        }
    });
}

pub(in crate::window::access) fn wrapped(x: &mut Ui, h: &Harness) -> String {
    let cols = x
        .surfaces
        .tabs
        .as_ref()
        .unwrap()
        .state
        .with(|s| s.term.cols());
    let before = "x".repeat(cols - 2);
    let target = "界e\u{301}😀";
    feed(h, x, format!("\x1b[2J\x1b[H{before}{target}z").as_bytes());
    show(x);
    target.into()
}

pub(in crate::window::access) fn like_drag(x: &mut Ui, target: &str) {
    use xiu_term::select::{Point, SelKind};
    let state = x.surfaces.tabs.as_ref().unwrap().state.clone();
    let (before, reader) = state.with(|s| (*s.term.cursor(), s.term.selection().copied().unwrap()));
    assert_eq!(
        state.with(|s| s.term.selection_text()).as_deref(),
        Some(target)
    );
    x.clipboard.writes = Some(Vec::new());
    let mut copy = stroke("KeyC", "C");
    copy.mods = BOTH;
    assert_eq!(x.route_stroke(&copy, false, false), TabKey::Copy);
    x.copy_selection();
    assert_eq!(x.clipboard.text().as_deref(), Some(target));
    state.with(|s| {
        let t = &mut s.term;
        let line = t.line_of(0, 0);
        t.select_start(
            Point {
                line,
                col: t.cols() - 2,
            },
            SelKind::Chars,
        );
        t.select_extend(Point {
            line: line + 1,
            col: 1,
        });
        assert_eq!(t.selection(), Some(&reader));
        assert_eq!(t.selection_text().as_deref(), Some(target));
        assert_eq!(*t.cursor(), before);
    });
}

/// Both tabs show the same text, so only the tab itself tells them apart.
#[test]
fn a_range_queued_before_a_dialog_or_a_change_of_tab_selects_nothing() {
    for dialog in [true, false] {
        let (mut x, h) = named();
        for h in &h[..2] {
            feed(h, &mut x, b"\x1b[2J\x1b[Hsame");
        }
        show(&mut x);
        let t = tree(&x);
        let node = t.document().unwrap();
        let request = Passage::of(node)
            .unwrap()
            .request(0..4, RangeOp::Select)
            .unwrap();
        let ask = Action::TextRange(request);
        if dialog {
            x.open_menu();
        } else {
            x.select_id(1);
        }
        assert_eq!(x.access_step(0, node.id, ask), Step::Nothing);
        let state = x.surfaces.tabs.as_ref().unwrap().state.clone();
        assert!(state.with(|s| s.term.selection().is_none()));
    }
}
