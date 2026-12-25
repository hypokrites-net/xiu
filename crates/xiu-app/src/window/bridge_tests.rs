//! The keyboard bridge that `shell/xiu-keyboard.zeta` uses, seen from the window: the shell
//! asks, the user answers in Xiu's own question, and the shell reads one acknowledgement. Whatever
//! happens to that answer, the tab is a working terminal afterwards.
use super::ime_tests::{sent, two_tabs};
use super::tests::{recv, stroke};
use super::*;
use std::sync::mpsc::Sender;
use xiu_term::keyboard::APPROVAL_MS;
use xiu_term::layout::Layout as KeyLayout;

fn ask(x: &mut Xiu<()>, id: u64, port: &super::ime_tests::Ports, request: &str) {
    say(
        &port.1,
        &format!("\x1b]20463;xiu-keyboard;1;{request}\x1b\\"),
    );
    recv(&port.3);
    assert!(x.tab_wake(id).is_none());
}

fn say(output: &Sender<Vec<u8>>, text: &str) {
    output.send(text.as_bytes().to_vec()).unwrap();
}

/// Present the question in full, as an approval requires, and choose Allow.
fn allow(x: &mut Xiu<()>, now: u64) {
    let layout = x.surfaces.widget().map(|menu| {
        menu::layout(
            menu,
            (640, 480),
            xiu_core::grid::CellSize {
                width: 8,
                height: 16,
            },
            1.0,
            menu::Anchor::Center,
            |_| 1,
        )
    });
    x.widget_pointer.presented(&x.surfaces, layout);
    x.answer_widget(now, MenuOutcome::Activate(menu::Action::AllowKeyboard));
}

fn poll(x: &mut Xiu<()>, now: u64) -> bool {
    let (mut redraw, mut deadline) = (false, None);
    assert!(x.poll_tabs(now, &mut redraw, &mut deadline).is_none());
    x.follow_overlay();
    redraw
}

/// Keys, composed text and the layout are the shell's again, in the tab at the front.
fn plain(x: &mut Xiu<()>, now: u64, id: u64, port: &super::ime_tests::Ports, case: &str) {
    assert!(x.surfaces.widget().is_none(), "{case}");
    let (layout, exclusive, _) = x.key_state(now);
    assert_eq!(layout, KeyLayout::System, "{case}");
    assert!(!exclusive && x.ime_enabled(layout, exclusive), "{case}");
    let mut key = stroke("KeyZ", "z");
    assert_eq!(x.route_stroke(&key, exclusive, false), TabKey::Program);
    x.program_stroke(now, &key);
    key.pressed = false;
    assert_eq!(x.route_stroke(&key, exclusive, false), TabKey::Program);
    x.program_stroke(now, &key);
    x.ime_input(now, Ime::Commit("語".into()));
    assert_eq!(sent(x, id, &port.0), "z語", "{case}");
}

const REQUESTS: [(&str, &str); 3] = [
    ("scan", "scan"),
    ("set;system", "ok"),
    ("test;german", "test"),
];

#[test]
fn an_allowed_request_is_acknowledged_once_however_often_it_is_answered() {
    for (request, kind) in REQUESTS {
        let (mut x, [one, two]) = two_tabs();
        ask(&mut x, 1, &one, request);
        assert!(!x.ime_enabled(KeyLayout::System, false));
        allow(&mut x, 1);
        allow(&mut x, 2);
        let reply = recv(&one.0);
        let tag = format!("#xiu-keyboard-v1 {kind} - ");
        assert!(reply.starts_with(tag.as_bytes()), "{request}");
        assert_eq!(reply.iter().filter(|&&b| b == b'\r').count(), 1);
        // The client's own end of the exchange (its `always` block).
        ask(&mut x, 1, &one, "off");
        assert_eq!(sent(&mut x, 2, &two.0), "", "{request}");
        plain(&mut x, 3, 1, &one, request);
    }
}

#[test]
fn a_question_nobody_answers_ends_and_leaves_a_plain_terminal() {
    for (request, _) in REQUESTS {
        let (mut x, [one, _two]) = two_tabs();
        ask(&mut x, 1, &one, request);
        let due = x.surfaces.tabs.as_ref().unwrap().state.with(|s| {
            s.term
                .keyboard_deadline()
                .expect("the window wakes for the end of the question")
        });
        assert!(due >= APPROVAL_MS);
        poll(&mut x, due - 1);
        assert!(x.surfaces.widget().is_some());
        // The question's end is a frame of its own, without any output.
        assert!(poll(&mut x, due), "{request}");
        plain(&mut x, due, 1, &one, request);
        // A late answer has no question left, in the same frame or after it.
        allow(&mut x, due + 1);
        plain(&mut x, due + 1, 1, &one, request);
    }
}

#[test]
fn an_answer_after_the_deadline_or_after_the_client_gave_up_is_void() {
    for (request, _) in REQUESTS {
        for gave_up in [false, true] {
            let (mut x, [one, _two]) = two_tabs();
            ask(&mut x, 1, &one, request);
            let now = if gave_up {
                // The reader has seen `off`; the window still shows the question.
                say(&one.1, "\x1b]20463;xiu-keyboard;1;off\x1b\\");
                recv(&one.3);
                2
            } else {
                APPROVAL_MS * 2
            };
            assert!(x.surfaces.widget().is_some());
            allow(&mut x, now);
            poll(&mut x, now);
            plain(&mut x, now, 1, &one, request);
        }
    }
}

#[test]
fn an_answer_never_reaches_another_tab() {
    for (request, _) in REQUESTS {
        let (mut x, [one, two]) = two_tabs();
        // The user leaves the question for another tab, and answers there.
        ask(&mut x, 1, &one, request);
        x.select_id(2);
        poll(&mut x, 1);
        allow(&mut x, 2);
        plain(&mut x, 2, 2, &two, request);
        // A tab behind the front cannot ask, nor be answered when it comes forward.
        ask(&mut x, 1, &one, request);
        allow(&mut x, 3);
        plain(&mut x, 3, 2, &two, request);
        x.select_id(1);
        poll(&mut x, 4);
        plain(&mut x, 4, 1, &one, request);
        assert_eq!(sent(&mut x, 2, &two.0), "", "{request}");
    }
}
