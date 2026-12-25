use super::*;
use xiu_core::shell::{Shell, ShellInfo};

fn shell() -> Shell {
    Shell::new(ShellInfo {
        version: "reply-marker".into(),
        renderer: "test".into(),
        adapter: String::new(),
        account: "account-marker".into(),
    })
}

// The fake UI consumes the real ticket synchronously, including in the transport tests.
pub(super) fn test_dispatcher() -> Dispatcher {
    Dispatcher::new(|dispatch, ticket| {
        dispatch.execute(ticket, &mut shell(), &[17]);
    })
}

const OWNER: Caller = Caller {
    account_matches: true,
    same_session: true,
    integrity_at_least_window: true,
    window_session_is_admin: false,
};

fn refusal(why: &str) -> [Chunk; 2] {
    let line = format!("xiu: {why}\n");
    [Chunk::Err(line.into()), Chunk::End(Status::Refused)]
}

/// What a caller reads when no further tab may open.
const TOO_MANY: &str = "a window holds 64 tabs, and xiu opens at most 8 a minute";

/// What a caller of another session reads.
fn other_session() -> [Chunk; 2] {
    refusal(xiu_command::session::OTHER_SESSION)
}

fn call(args: &[&str]) -> Call {
    Call {
        args: args.iter().map(|s| (*s).to_owned()).collect(),
        folder: b"folder-marker".into(),
        size: Some((80, 25)),
        tab: None,
    }
}

struct Peer {
    input: io::Cursor<Vec<u8>>,
    output: Vec<u8>,
    identity: Option<Caller>,
    closed: bool,
}

impl Peer {
    fn new(bytes: Vec<u8>) -> Self {
        Self {
            input: io::Cursor::new(bytes),
            output: Vec::new(),
            identity: Some(OWNER),
            closed: false,
        }
    }

    fn run(&mut self, dispatch: &Dispatcher) -> Vec<Chunk> {
        serve(self, dispatch, &AtomicBool::new(false));
        let mut chunks = Vec::new();
        let mut answer = self.output.as_slice();
        let mut decoder = Decoder::new(Direction::Answer);
        while !answer.is_empty() {
            let Progress::Message {
                message: Message::Chunk(chunk),
                consumed,
            } = decoder.push(answer)
            else {
                panic!("bad answer")
            };
            answer = &answer[consumed..];
            chunks.push(chunk);
        }
        decoder.finish().unwrap();
        chunks
    }
}

impl Read for Peer {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        self.input.read(bytes)
    }
}

impl Write for Peer {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let n = bytes.len().min(3);
        self.output.extend(&bytes[..n]);
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Connection for Peer {
    fn caller(&self) -> io::Result<Caller> {
        self.identity.ok_or(io::ErrorKind::PermissionDenied.into())
    }
    fn disconnected(&self) -> bool {
        self.closed
    }
}

#[test]
fn only_os_facts_can_admit_a_command() {
    let other = Caller {
        account_matches: false,
        ..OWNER
    };
    let remote = Caller {
        same_session: false,
        ..OWNER
    };
    let lower = Caller {
        integrity_at_least_window: false,
        ..OWNER
    };
    let never = Dispatcher::new(|_, _| panic!("refusal must precede wake"));
    for (identity, args) in [
        (None, &["version"][..]),
        (Some(other), &["version"]),
        (Some(lower), &["backend"]),
        (Some(remote), &["title", "same_session=true"]),
        (Some(remote), &["scene", "reset"]),
        (Some(remote), &["scheme", "set", "mystify"]),
        (Some(remote), &["tab"]),
        (Some(remote), &["open", "shell://"]),
    ] {
        let mut peer = Peer::new(call(args).encode().unwrap());
        peer.identity = identity;
        let chunks = peer.run(&never);
        if identity == Some(remote) {
            assert_eq!(chunks, other_session());
        } else if identity == Some(lower) {
            let why = "the Xiu window runs with more rights than this program";
            assert_eq!(chunks, refusal(why));
        } else {
            // another account is told nothing
            assert_eq!(chunks, [Chunk::End(Status::Refused)]);
        }
    }
    let mut query = Peer::new(call(&["version"]).encode().unwrap());
    query.identity = Some(remote);
    let chunks = query.run(&test_dispatcher());
    assert!(matches!(
        &chunks[..],
        [Chunk::Out(_), Chunk::End(Status::Done)]
    ));
    assert_eq!(authorize(Rating::Log, OWNER), Err(Decision::Admin));
    assert!(
        authorize(
            Rating::Log,
            Caller {
                window_session_is_admin: true,
                ..OWNER
            },
        )
        .is_ok()
    );
}

#[test]
fn every_profile_operation_requires_the_window_s_session_and_edits_without_launching() {
    let ctx = Mutex::new(shell());
    let ui = Dispatcher::new(move |dispatch, ticket| {
        let mut shell = ctx.lock().unwrap();
        assert!(dispatch.execute(ticket, &mut *shell, &[17]).is_some());
        assert_eq!(shell.take_tab(), None);
    });
    let other = Dispatcher::new(|_, _| panic!("other session woke UI"));
    let remote = Caller {
        same_session: false,
        ..OWNER
    };
    let url = "https://example.org/profile-marker";
    for (args, expected) in [
        (&["profile", "new", "demo"][..], None),
        (&["profile", "set", "demo", "url", url], None),
        (&["profile", "show", "demo"], Some(url)),
        (&["profile", "list"], Some("demo")),
        (&["profile", "delete", "demo"], None),
    ] {
        let mut request = call(args);
        request.tab = Some(17);
        let mut peer = Peer::new(request.encode().unwrap());
        peer.identity = Some(remote);
        assert_eq!(peer.run(&other), other_session());
        let chunks = Peer::new(request.encode().unwrap()).run(&ui);
        assert_eq!(chunks.last(), Some(&Chunk::End(Status::Done)));
        if let Some(text) = expected {
            assert!(chunks.iter().any(|chunk| matches!(chunk,
                Chunk::Out(bytes) if String::from_utf8_lossy(bytes).contains(text)
            )));
        }
    }
    assert!(ui.0.openings.lock().unwrap().0.is_empty());
}

#[test]
fn a_program_asked_for_through_the_wire_is_refused_until_the_window_answers() {
    let ctx = std::sync::Arc::new(Mutex::new(shell()));
    let window = ctx.clone();
    let ui = Dispatcher::new(move |dispatch, ticket| {
        let mut shell = window.lock().unwrap();
        dispatch.execute(ticket, &mut *shell, &[17]);
    });
    let args = ["profile", "set", "default", "program", "marker"];
    for tab in [None, Some(0), Some(17)] {
        let mut request = call(&args);
        request.tab = tab;
        let chunks = Peer::new(request.encode().unwrap()).run(&ui);
        assert_eq!(chunks.last(), Some(&Chunk::End(Status::Refused)));
        assert!(chunks.iter().any(|chunk| matches!(chunk,
            Chunk::Err(bytes) if String::from_utf8_lossy(bytes).contains("asks first")
        )));
        let shell = ctx.lock().unwrap();
        assert!(shell.asks());
        assert!(shell.profiles().get("default").unwrap().program.is_empty());
    }
    let mut shell = ctx.lock().unwrap();
    let shown = shell.asked_starts();
    assert_eq!(shown[0].command, "marker");
    assert!(shell.answer_asked(&shown, true));
    assert_eq!(shell.profiles().get("default").unwrap().program, "marker");
}

#[test]
fn wire_can_neither_invoke_editor_actions_nor_retarget_a_stale_tab() {
    let never = Dispatcher::new(|_, _| panic!("local command reached UI"));
    for local in [
        "clear", "exit", "echo", "whoami", "keymap", "keyscan", "scheme", "unknown",
    ] {
        let mut peer = Peer::new(call(&[local]).encode().unwrap());
        assert_eq!(peer.run(&never), [Chunk::End(Status::Usage)]);
    }
    let mut stale = call(&["title", "wrong tab"]);
    stale.tab = Some(16);
    let mut peer = Peer::new(stale.encode().unwrap());
    assert_eq!(
        peer.run(&test_dispatcher()),
        [
            Chunk::Err(b"tab unknown\n".into()),
            Chunk::End(Status::Failed)
        ]
    );
}

#[test]
fn tab_ticket_checks_stable_ids_and_lists_in_display_order() {
    use xiu_command::TabInfo;

    let ui = Dispatcher::new(|dispatch, ticket| {
        let mut ctx = shell();
        ctx.set_tabs(vec![
            TabInfo {
                title: "First".into(),
                url: "shell://".into(),
                state: "running",
            },
            TabInfo {
                title: "Second".into(),
                url: "wsl://".into(),
                state: "ended",
            },
        ]);
        if let Some(change) = dispatch.execute(ticket, &mut ctx, &[11, 17]) {
            assert!(matches!(change.tab, Some(0 | 11 | 17)));
        }
        assert_eq!(ctx.take_tab(), None);
    });
    for id in [0, 1, 2, 11, 17] {
        let mut list = call(&["tab"]);
        list.tab = Some(id);
        let chunks = Peer::new(list.encode().unwrap()).run(&ui);
        if matches!(id, 1 | 2) {
            assert_eq!(chunks.last(), Some(&Chunk::End(Status::Failed)));
        } else {
            assert_eq!(
                chunks,
                [
                    Chunk::Out(b"1  First  shell://  running\n".into()),
                    Chunk::Out(b"2  Second  wsl://  ended\n".into()),
                    Chunk::End(Status::Done),
                ]
            );
        }
    }
}

#[test]
fn ticket_cannot_invoke_a_viewer_or_bypass_session_resolution() {
    let ui = Dispatcher::new(|dispatch, ticket| {
        let mut ctx = shell();
        assert!(dispatch.execute(ticket, &mut ctx, &[]).is_none());
        assert_eq!(ctx.take_tab(), None);
    });
    for (url, message) in [
        ("https://example.org/", "A local viewer gesture is required"),
        ("file:///work/notes", "A local viewer gesture is required"),
        ("ssh://-demo@example.org", "Invalid session URL"),
        ("wsl://extra", "Session URL refused"),
        ("shell://\n", "Invalid session URL"),
        ("other://", "Unknown session URL scheme"),
    ] {
        for args in [&["open", url][..], &["tab", "new", url]] {
            assert_eq!(
                Peer::new(call(args).encode().unwrap()).run(&ui),
                [
                    Chunk::Err(format!("{message}\n").into_bytes()),
                    Chunk::End(Status::Refused),
                ]
            );
        }
    }
    assert!(ui.0.openings.lock().unwrap().0.is_empty());
}

#[test]
fn ssh_desktop_ticket_queues_the_resolved_address_for_the_window() {
    let ui = Dispatcher::new(|dispatch, ticket| {
        let mut ctx = shell();
        assert!(dispatch.execute(ticket, &mut ctx, &[]).is_some());
        assert_eq!(
            ctx.take_tab(),
            Some(xiu_command::TabRequest::Open(
                "ssh://dev@example.org:9771".into()
            ))
        );
    });
    for args in [
        &["open", "ssh://dev@example.org:9771"][..],
        &["tab", "new", "ssh://dev@example.org:9771"],
    ] {
        assert_eq!(
            Peer::new(call(args).encode().unwrap()).run(&ui),
            [Chunk::End(Status::Done)]
        );
    }
}

#[test]
fn open_and_tab_new_share_the_wire_limit_and_check_all_slots() {
    use xiu_command::TabRequest;

    let ui = Dispatcher::new(|dispatch, ticket| {
        let mut ctx = shell();
        let changed = dispatch.execute(ticket, &mut ctx, &[2, 4]).is_some();
        assert_eq!(
            ctx.take_tab(),
            changed.then(|| TabRequest::Open("shell://".into()))
        );
        assert_eq!(ctx.take_tab(), None);
    });
    for n in 0..10 {
        let args = if n % 2 == 0 {
            &["tab", "new", "shell://"][..]
        } else {
            &["open", "shell://"]
        };
        let expected = match n {
            0..8 => vec![Chunk::End(Status::Done)],
            _ => refusal(TOO_MANY).to_vec(),
        };
        assert_eq!(Peer::new(call(args).encode().unwrap()).run(&ui), expected);
    }
    let full = Dispatcher::new(|dispatch, ticket| {
        let mut ctx = shell();
        let ids = (1..=64).collect::<Vec<_>>();
        assert!(dispatch.execute(ticket, &mut ctx, &ids).is_none());
        assert_eq!(ctx.take_tab(), None);
    });
    for args in [&["open", "wsl://"][..], &["tab", "new", "shell://"]] {
        assert_eq!(
            Peer::new(call(args).encode().unwrap()).run(&full),
            refusal(TOO_MANY).to_vec()
        );
    }
}

#[test]
fn times_crosses_the_desktop_wire_only_as_an_explicit_action() {
    for (arg, expected) in [("on", Some(true)), ("off", Some(false)), ("toggle", None)] {
        let ui = Dispatcher::new(move |dispatch, ticket| {
            let mut shell = shell();
            assert_eq!(
                dispatch.execute(ticket, &mut shell, &[17]).is_some(),
                expected.is_some()
            );
            assert_eq!(shell.take_times(), expected);
        });
        let chunks = Peer::new(call(&["times", arg]).encode().unwrap()).run(&ui);
        let status = if expected.is_some() {
            Status::Done
        } else {
            Status::Usage
        };
        assert_eq!(chunks.last(), Some(&Chunk::End(status)));
    }
}

#[test]
fn scene_only_changes_the_window_for_a_valid_reset_on_the_ui_ticket() {
    for valid in [false, true] {
        let ui = Dispatcher::new(move |dispatch, ticket| {
            let mut shell = shell();
            let changed = dispatch.execute(ticket, &mut shell, &[17]);
            assert_eq!(changed.is_some(), valid);
            assert_eq!(
                shell.take_scene_reset(),
                valid.then(xiu_core::scene::Scene::default)
            );
            assert_eq!(shell.take_scene_reset(), None);
        });
        let mut request = call(&["scene", "reset"]);
        if !valid {
            request.args.push("extra".into());
        }
        let chunks = Peer::new(request.encode().unwrap()).run(&ui);
        if valid {
            assert_eq!(chunks, [Chunk::End(Status::Done)]);
        } else {
            assert_eq!(
                chunks,
                [
                    Chunk::Err(b"usage: scene reset\n".into()),
                    Chunk::End(Status::Usage)
                ]
            );
        }
    }
}

#[test]
fn title_runs_on_a_ticket_exactly_once() {
    let ui = Dispatcher::new(|dispatch, ticket| {
        let mut shell = shell();
        assert_eq!(
            dispatch.execute(ticket, &mut shell, &[17]).unwrap().tab,
            Some(17)
        );
        assert_eq!(shell.take_title().as_deref(), Some("demo 修"));
        assert!(dispatch.execute(ticket, &mut shell, &[17]).is_none());
        assert_eq!(shell.take_title(), None);
    });
    let mut title = call(&["title", "demo 修"]);
    title.tab = Some(17);
    let mut client = Peer::new(title.encode().unwrap());
    assert_eq!(client.run(&ui).last(), Some(&Chunk::End(Status::Done)));
}

#[test]
fn disconnect_cancels_before_a_late_wake() {
    let ui = Dispatcher::new(|_, _| {});
    let reply = ui.submit(call(&["title", "cancelled"]), || true);
    assert_eq!(reply.decision, Decision::Cancelled);
    let mut shell = shell();
    assert!(ui.execute(1, &mut shell, &[]).is_none());
    assert_eq!(shell.take_title(), None);
    let mut closed = Peer::new(call(&["title", "cancelled"]).encode().unwrap());
    closed.closed = true;
    assert_eq!(
        closed.run(&Dispatcher::new(|_, _| panic!("closed"))),
        [Chunk::End(Status::Failed)]
    );
}

#[test]
fn invalid_or_oversize_or_late_never_dispatches() {
    let valid = call(&["version"]).encode().unwrap();
    let mut largest = call(&["version"]);
    largest
        .folder
        .resize(largest.folder.len() + wire::CALL_MAX - valid.len(), 0);
    let largest = largest.encode().unwrap();
    assert_eq!(largest.len(), wire::CALL_MAX);
    assert_eq!(
        Peer::new(largest.clone()).run(&test_dispatcher()).last(),
        Some(&Chunk::End(Status::Done))
    );
    let too_big = [
        vec![wire::VERSION, 1],
        ((wire::CALL_MAX - 5) as u32).to_le_bytes().to_vec(),
    ]
    .concat();
    for bad in [
        vec![],
        vec![0],
        vec![wire::VERSION, 1, 0, 0, 0, 0],
        too_big,
        valid[..valid.len() - 1].into(),
        valid.repeat(2),
        [largest, vec![0]].concat(),
    ] {
        let mut peer = Peer::new(bad);
        assert_eq!(
            peer.run(&Dispatcher::new(|_, _| panic!("bad frame"))),
            [Chunk::End(Status::Refused)]
        );
    }
    let mut peer = Peer::new(valid);
    assert_eq!(
        read_call(
            &mut peer,
            Instant::now() - Duration::from_secs(6),
            &AtomicBool::new(false)
        ),
        Err(Decision::Timeout)
    );
}

#[test]
fn eight_successful_opens_per_rolling_minute_and_sixty_four_total() {
    let ui = test_dispatcher();
    let t = Instant::now();
    for _ in 0..8 {
        assert_eq!(
            ui.run(&["open"], 1, t, |_| Status::Failed).status,
            Status::Failed
        );
    }
    for i in 0..8 {
        assert_eq!(
            ui.run(&["tab", "new"], 1, t + Duration::from_secs(i), |_| {
                Status::Done
            })
            .status,
            Status::Done
        );
    }
    let before = t + Duration::from_millis(59999);
    let after = t + Duration::from_secs(60);
    let ninth = ui.run(&["open"], 1, before, |_| panic!("ninth"));
    assert_eq!(ninth.decision, Decision::Limit);
    assert_eq!(ninth.status, Status::Refused);
    assert_eq!(ninth.chunks, refusal(TOO_MANY)[..1]);
    assert_eq!(
        ui.run(&["tab", "new"], 64, after, |_| panic!("full"))
            .decision,
        Decision::Limit
    );
    assert_eq!(
        ui.run(&["open"], 63, after, |_| Status::Done).status,
        Status::Done
    );
    assert_eq!(
        ui.run(&["tab", "new"], 1, after, |_| panic!("rolling"))
            .decision,
        Decision::Limit
    );
    assert_eq!(
        ui.run(&["title"], 64, after, |_| Status::Done).status,
        Status::Done
    );
}

#[test]
fn exactly_one_static_record_per_call_including_rejections() {
    // The window owns the process logger. Capture the actual formatted records here, and pin the
    // one production sink and absence of raw connection diagnostics.
    let implementation = include_str!("mod.rs");
    assert!(implementation.contains(r#"|record| log::info!("{record}")"#));
    for source in [
        implementation,
        include_str!("windows.rs"),
        include_str!("windows/security.rs"),
        include_str!("unix.rs"),
    ] {
        assert_eq!(
            source.matches("log::").count(),
            usize::from(source == implementation)
        );
    }
    let dispatch = test_dispatcher();
    let mut remote = Peer::new(call(&["title", "argument-marker"]).encode().unwrap());
    remote.identity = Some(Caller {
        same_session: false,
        ..OWNER
    });
    for (mut peer, expected) in [
        (
            Peer::new(call(&["version"]).encode().unwrap()),
            "id=8 check=Allowed exit=0",
        ),
        (
            Peer::new(call(&["title", "title-marker"]).encode().unwrap()),
            "id=7 check=Allowed exit=0",
        ),
        (remote, "id=7 check=Session exit=4"),
        (
            Peer::new(call(&["scene", "argument-marker"]).encode().unwrap()),
            "id=9 check=Allowed exit=2",
        ),
        (
            Peer::new(call(&["tab", "new", "shell://"]).encode().unwrap()),
            "id=11 check=Allowed exit=0",
        ),
        (
            Peer::new(
                call(&["open", "https://example.org/marker"])
                    .encode()
                    .unwrap(),
            ),
            "id=12 check=Address exit=4",
        ),
        (
            Peer::new(call(&["profile"]).encode().unwrap()),
            "id=13 check=Allowed exit=2",
        ),
        (
            Peer::new(
                call(&[
                    "profile",
                    "new",
                    "demo",
                    "https://example.org/profile-marker",
                ])
                .encode()
                .unwrap(),
            ),
            "id=17 check=Allowed exit=0",
        ),
        (
            Peer::new(call(&["unknown-marker"]).encode().unwrap()),
            "id=0 check=Unknown exit=2",
        ),
        (Peer::new(vec![0]), "id=0 check=Frame exit=4"),
    ] {
        let mut lines = Vec::new();
        serve_logged(&mut peer, &dispatch, &AtomicBool::new(false), |record| {
            lines.push(record.to_string())
        });
        assert_eq!(lines.len(), 1, "{lines:?}");
        let ms = lines[0]
            .strip_prefix(&format!("cli.call {expected} ms="))
            .unwrap();
        assert!(ms.parse::<u128>().is_ok());
    }
}

#[test]
fn shutdown_signals_every_worker_before_join_and_returns_after_all_close() {
    let mut server = Server::default();
    let (tx, rx) = mpsc::channel();
    let (ready, started) = mpsc::channel();
    for i in 0..4 {
        let tx = tx.clone();
        let ready = ready.clone();
        server
            .spawn(move |stop| {
                ready.send(()).unwrap();
                while !stop.load(Ordering::Acquire) {
                    thread::park();
                }
                tx.send(i).unwrap();
            })
            .unwrap();
    }
    for _ in 0..4 {
        started.recv().unwrap();
    }
    drop(server);
    let mut closed = rx.try_iter().collect::<Vec<_>>();
    closed.sort();
    assert_eq!(closed, [0, 1, 2, 3]);
}
