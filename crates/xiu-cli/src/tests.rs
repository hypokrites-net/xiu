use super::*;
use discovery::{BAD_SOCKET, Error, Peer, address_id, reachable, select, socket_prefix};
use xiu_command::wire::{AnswerEncoder, CALL_MAX};

const PIPE: &str = r"\\.\pipe\liminal-xiu-";
const ONE: &str = r"\\.\pipe\liminal-xiu-7-0123456789abcdef";
const TWO: &str = r"\\.\pipe\liminal-xiu-42-fedcba9876543210";

fn parse(s: &str) -> Option<u32> {
    address_id(s, PIPE, "")
}
fn peer(process: u32) -> Peer {
    Peer {
        process,
        same_user: true,
        same_session: true,
        expected_image: true,
    }
}

#[test]
fn exact_local_addresses_only() {
    assert_eq!(parse(ONE), Some(7));
    for bad in [
        r"\\remote\pipe\liminal-xiu-7-0123456789abcdef",
        r"\\.\pipe\liminal-xiu-7-short",
        r"\\.\pipe\liminal-xiu-0-0123456789abcdef",
        r"\\.\pipe\liminal-xiu-7-0123456789abcdeg",
    ] {
        assert_eq!(parse(bad), None);
    }
    let socket = |s: &str| address_id(s, "/run/user/7/liminal-xiu/", ".sock");
    assert_eq!(
        socket("/run/user/7/liminal-xiu/42-fedcba9876543210.sock"),
        Some(42)
    );
    for bad in [
        ONE,
        "/tmp/42-fedcba9876543210.sock",
        "/run/user/7/liminal-xiu/../42-fedcba9876543210.sock",
    ] {
        assert_eq!(socket(bad), None);
    }
    assert_eq!(
        select::<()>(
            None,
            Rating::Act,
            Some(ONE),
            None,
            socket,
            || panic!(),
            |_| panic!()
        )
        .unwrap_err()
        .status,
        Status::Refused
    );
}

#[test]
fn inherited_address_skips_scan_and_explicit_window_clears_tab() {
    let open = |s: &str| Ok((parse(s).unwrap(), peer(parse(s).unwrap())));
    assert_eq!(
        select(
            None,
            Rating::Act,
            Some(ONE),
            Some("9"),
            parse,
            || panic!(),
            open
        )
        .unwrap(),
        (7, Some(9))
    );
    assert_eq!(
        select(
            Some(42),
            Rating::Act,
            Some(ONE),
            Some("9"),
            parse,
            || Ok(vec![ONE.into(), TWO.into()]),
            |s| {
                assert_eq!(s, TWO);
                open(s)
            }
        )
        .unwrap(),
        (42, None)
    );
    assert_eq!(
        select::<()>(
            None,
            Rating::Act,
            Some(ONE),
            Some("bad"),
            parse,
            || panic!(),
            |_| panic!()
        )
        .unwrap_err()
        .status,
        Status::Usage
    );
}

#[test]
fn a_refusal_says_why_and_what_to_do() {
    let refusal = |rating, socket, peer: Peer| {
        let mut peer = Some(peer);
        let open = |_: &str| Ok(((), peer.take().unwrap()));
        select(
            None,
            rating,
            socket,
            None,
            parse,
            || Ok(vec![ONE.into()]),
            open,
        )
        .map_err(|e| {
            assert_eq!(e.status, Status::Refused);
            e.reason
        })
    };
    let elsewhere = || Peer {
        same_session: false,
        ..peer(7)
    };
    let other_user = Peer {
        same_user: false,
        ..elsewhere()
    };
    let reason = xiu_command::session::OTHER_SESSION;
    assert_eq!(refusal(Rating::Act, None, elsewhere()), Err(reason.into()));
    assert_eq!(
        refusal(Rating::Act, Some(ONE), elsewhere()),
        Err(reason.into())
    );
    assert!(refusal(Rating::Query, None, elsewhere()).is_ok());
    let generic = Error::refused().reason;
    assert_eq!(refusal(Rating::Act, None, other_user), Err(generic));
    let stray = refusal(Rating::Act, Some("elsewhere"), peer(7));
    assert_eq!(stray, Err(BAD_SOCKET.into()));
    // what the system's own part found out is passed on
    let told = select::<()>(
        None,
        Rating::Act,
        Some(ONE),
        None,
        parse,
        || panic!(),
        |_| Err(Error::because("told")),
    );
    assert_eq!(told.unwrap_err().reason, "told");
}

#[test]
fn a_runtime_folder_must_be_named_and_absolute() {
    let missing = socket_prefix(None).unwrap_err();
    assert_eq!(missing.status, Status::NoWindow);
    assert!(missing.reason.contains("XDG_RUNTIME_DIR"));
    let relative = socket_prefix(Some("relative")).unwrap_err();
    assert_eq!(relative.status, Status::Refused);
    assert_eq!(
        socket_prefix(Some("/run/user/7/")).unwrap().1,
        "/run/user/7/liminal-xiu/"
    );
}

#[test]
fn an_address_of_the_other_system_is_as_good_as_none() {
    let given = |address: &str| (Some(address.to_owned()), Some("9".to_owned()));
    let of = |address: &str| {
        let (socket, tab) = given(address);
        reachable(socket, tab, platform::foreign)
    };
    let socket = "/run/user/7/liminal-xiu/42-fedcba9876543210.sock";
    let (ours, theirs) = if cfg!(windows) {
        (ONE, socket)
    } else {
        (socket, ONE)
    };
    assert_eq!(of(theirs), (None, None));
    assert_eq!(of(ours), given(ours));
    // anything else is not passed over: `select` refuses it
    assert_eq!(of("elsewhere"), given("elsewhere"));
    let tab = Some("9".to_owned());
    assert_eq!(reachable(None, tab.clone(), platform::foreign), (None, tab));
}

#[test]
fn discovery_counts_only_verified_windows() {
    let list = || Ok(vec!["unrelated".into(), TWO.into(), ONE.into()]);
    let multiple = select(None, Rating::Act, None, None, parse, list, |s| {
        Ok(((), peer(parse(s).unwrap())))
    })
    .unwrap_err();
    assert_eq!(multiple.status, Status::Usage);
    assert!(multiple.reason.contains("--window") && multiple.reason.contains("[7, 42]"));
    let single = select(None, Rating::Act, None, None, parse, list, |s| {
        let mut p = peer(parse(s).unwrap());
        p.same_user = s == ONE;
        Ok((p.process, p))
    })
    .unwrap();
    assert_eq!(single, (7, None));
}

#[derive(Default, Debug)]
struct Memory {
    sent: Vec<u8>,
    reply: io::Cursor<Vec<u8>>,
}

impl Memory {
    fn answer(chunks: &[Chunk]) -> Self {
        let mut encoder = AnswerEncoder::default();
        let bytes = chunks
            .iter()
            .flat_map(|c| encoder.encode(c).unwrap())
            .collect();
        Self {
            reply: io::Cursor::new(bytes),
            sent: Vec::new(),
        }
    }
}

impl Read for Memory {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.reply.read(&mut buf[..3])
    }
}

impl Write for Memory {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.sent.write(bytes)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn words(s: &str) -> Vec<String> {
    s.split_whitespace().map(str::to_owned).collect()
}
fn metadata() -> io::Result<Metadata> {
    Ok((b"folder".to_vec(), Some((120, 55))))
}

#[test]
fn wrong_server_never_gets_a_byte() {
    for p in [
        peer(42),
        Peer {
            same_user: false,
            ..peer(7)
        },
        Peer {
            same_session: false,
            ..peer(7)
        },
        Peer {
            expected_image: false,
            ..peer(7)
        },
    ] {
        let mut stream = Memory::default();
        let mut candidate = Some((&mut stream, p));
        let status = run(
            words("title private"),
            true,
            &mut Vec::new(),
            &mut Vec::new(),
            |window, rating| {
                select(
                    window,
                    rating,
                    Some(ONE),
                    None,
                    parse,
                    || panic!(),
                    |_| Ok(candidate.take().unwrap()),
                )
            },
            metadata,
        )
        .unwrap();
        assert_eq!(status.code(), 4);
        assert!(stream.sent.is_empty());
    }
}

#[test]
fn registry_commands_round_trip_with_metadata_and_status() {
    for command in [
        "help overlay",
        "backend",
        "version",
        "scheme list",
        "scheme set mystify",
        "mystify off",
        "overlay toggle",
        "title two words",
    ] {
        for (end, code) in [
            (Status::Done, 0),
            (Status::Failed, 1),
            (Status::Usage, 2),
            (Status::Refused, 4),
        ] {
            let mut stream = Memory::answer(&[Chunk::Out(b"answer\n".to_vec()), Chunk::End(end)]);
            let mut out = Vec::new();
            let status = run(
                words(command),
                true,
                &mut out,
                &mut Vec::new(),
                |_, _| Ok((&mut stream, Some(8))),
                metadata,
            )
            .unwrap();
            assert_eq!(status.code(), code);
            let Progress::Message {
                message: Message::Call(call),
                consumed,
            } = Decoder::new(Direction::Call).push(&stream.sent)
            else {
                panic!()
            };
            assert_eq!(consumed, stream.sent.len());
            assert_eq!(
                call,
                Call {
                    args: words(command),
                    tab: Some(8),
                    folder: b"folder".to_vec(),
                    size: Some((120, 55))
                }
            );
            assert!(out.ends_with(b"answer\n"));
            assert_eq!(out.starts_with(b"xiu "), command == "version");
        }
    }
}

#[test]
fn no_answer_and_offline_version() {
    for (command, code) in [("backend", 3), ("version", 0), ("--window 42 version", 3)] {
        let mut out = Vec::new();
        let status = run::<Memory>(
            words(command),
            true,
            &mut out,
            &mut Vec::new(),
            |window, _| {
                assert_eq!(window, command.starts_with("--window").then_some(42));
                Err(Error::absent())
            },
            metadata,
        )
        .unwrap();
        assert_eq!(status.code(), code);
        if code == 0 {
            assert!(
                String::from_utf8(out)
                    .unwrap()
                    .contains(xiu_command::VERSION)
            );
        }
    }
    let mut stream = Memory::answer(&[Chunk::Out(vec![b'x'])]);
    assert_eq!(
        run(
            words("backend"),
            true,
            &mut Vec::new(),
            &mut Vec::new(),
            |_, _| Ok((&mut stream, None)),
            metadata
        )
        .unwrap()
        .code(),
        3
    );
}

#[test]
fn local_help_tracks_registry_and_bad_usage_never_connects() {
    for (command, code) in [
        ("--help", 0),
        ("", 2),
        ("unknown", 2),
        ("--window 0 help", 2),
        ("--window", 2),
    ] {
        let mut out = Vec::new();
        let status = run::<Memory>(
            words(command),
            true,
            &mut out,
            &mut Vec::new(),
            |_, _| panic!(),
            || panic!(),
        )
        .unwrap();
        assert_eq!(status.code(), code);
        if code == 0 {
            let text = String::from_utf8(out).unwrap();
            assert_eq!(
                text.lines().skip(1).collect::<Vec<_>>(),
                builtins()
                    .help()
                    .map(|e| format_help(&e))
                    .collect::<Vec<_>>()
            );
        }
    }
}

#[test]
fn oversized_call_sends_nothing() {
    let mut stream = Memory::default();
    assert_eq!(
        run(
            vec!["title".into(), "a".repeat(CALL_MAX)],
            true,
            &mut Vec::new(),
            &mut Vec::new(),
            |_, _| Ok((&mut stream, None)),
            metadata
        )
        .unwrap()
        .code(),
        2
    );
    assert!(stream.sent.is_empty());
}

#[test]
fn neither_output_channel_can_drive_a_terminal() {
    let attack = b"\x00\r\t\x1b]0;title\x07\x1b[31m\x7f\x9b\x9d\xc2\x9b\xc2\x9d\xc2\x9c\n";
    let stream = Memory::answer(&[
        Chunk::Out(attack.to_vec()),
        Chunk::Err(attack.to_vec()),
        Chunk::End(Status::Done),
    ]);
    let (mut out, mut err) = (Vec::new(), Vec::new());
    run(
        words("backend"),
        true,
        &mut out,
        &mut err,
        |_, _| Ok((stream, None)),
        metadata,
    )
    .unwrap();
    assert_eq!(out, err);
    let text = String::from_utf8(out).unwrap();
    assert!(text.contains(r"\u{1b}]0;title\u{7}\u{1b}[31m"));
    assert!(text.contains(r"\u{9b}\u{9d}\u{9c}"));
    assert!(text.ends_with('\n'));
    assert!(!text.chars().any(|c| c.is_control() && c != '\n'));
}

#[test]
fn split_utf8_and_raw_bytes_stay_on_their_own_channels() {
    let stream = Memory::answer(&[
        Chunk::Out(vec![0xe4, 0xbf]),
        Chunk::Err(vec![0xc2]),
        Chunk::Out(vec![0xae, 0x9b, 0xe2, 0x80, 0xae]),
        Chunk::Err(vec![0x9d, 0xe2]),
        Chunk::End(Status::Done),
    ]);
    let (mut out, mut err) = (Vec::new(), Vec::new());
    run(
        words("backend"),
        true,
        &mut out,
        &mut err,
        |_, _| Ok((stream, None)),
        metadata,
    )
    .unwrap();
    assert_eq!(out, "\u{4fee}\\x9b\\u{202e}".as_bytes());
    assert_eq!(err, br"\u{9d}\xe2");
}

#[test]
fn only_registry_queries_can_cross_sessions() {
    for (name, expected) in [
        ("version", Status::Done),
        ("backend", Status::Done),
        ("help", Status::Done),
        ("scheme list", Status::Done),
        ("scheme set mystify", Status::Refused),
    ] {
        let mut stream = Memory::answer(&[Chunk::End(Status::Done)]);
        let mut candidate = Some((
            &mut stream,
            Peer {
                same_session: false,
                ..peer(7)
            },
        ));
        let status = run(
            words(name),
            true,
            &mut Vec::new(),
            &mut Vec::new(),
            |window, rating| {
                select(
                    window,
                    rating,
                    Some(ONE),
                    None,
                    parse,
                    || panic!(),
                    |_| Ok(candidate.take().unwrap()),
                )
            },
            metadata,
        )
        .unwrap();
        assert_eq!(status, expected, "{name}");
        assert_eq!(stream.sent.is_empty(), expected == Status::Refused);
    }
}

#[cfg(windows)]
#[test]
fn busy_pipe_does_not_hide_a_verified_window() {
    use windows_sys::Win32::Foundation::ERROR_PIPE_BUSY;
    let selected = select(
        None,
        Rating::Act,
        None,
        None,
        parse,
        || Ok(vec![ONE.into(), TWO.into()]),
        |name| {
            if name == ONE {
                Err(io::Error::from_raw_os_error(ERROR_PIPE_BUSY as i32).into())
            } else {
                Ok((42, peer(42)))
            }
        },
    )
    .unwrap();
    assert_eq!(selected, (42, None));
}

#[cfg(windows)]
#[test]
fn only_busy_pipes_list_retry_candidates() {
    use windows_sys::Win32::Foundation::ERROR_PIPE_BUSY;
    let error = select::<()>(
        None,
        Rating::Act,
        None,
        None,
        parse,
        || Ok(vec![TWO.into(), ONE.into()]),
        |_| Err(io::Error::from_raw_os_error(ERROR_PIPE_BUSY as i32).into()),
    )
    .unwrap_err();
    assert_eq!(error.status, Status::NoWindow);
    assert!(error.reason.contains("busy, try again"));
    assert!(!error.reason.contains("--window"));
    assert!(error.reason.contains("[7, 42]"));
}

#[test]
fn redirected_stdout_preserves_layout_only() {
    let stream = Memory::answer(&[
        Chunk::Out(b"a\tb\r\n\x1b".to_vec()),
        Chunk::End(Status::Done),
    ]);
    let mut out = Vec::new();
    run(
        words("backend"),
        false,
        &mut out,
        &mut Vec::new(),
        |_, _| Ok((stream, None)),
        metadata,
    )
    .unwrap();
    assert_eq!(out, b"a\tb\r\n\\u{1b}");
}

#[test]
fn metadata_failure_is_reported() {
    let mut err = Vec::new();
    let result = run(
        words("backend"),
        false,
        &mut Vec::new(),
        &mut err,
        |_, _| Ok((Memory::default(), None)),
        || Err(io::Error::other("missing folder")),
    );
    assert_eq!(report(result, &mut err).code(), 1);
    assert_eq!(err, b"xiu: missing folder\n");
}

/// docs/USAGE.md names every command and long flag `xiu --help` shows.
#[test]
fn usage_doc_lists_every_command_and_flag() {
    let doc = include_str!("../../../docs/USAGE.md");
    let mut out = Vec::new();
    run::<Memory>(
        words("--help"),
        true,
        &mut out,
        &mut Vec::new(),
        |_, _| panic!(),
        || panic!(),
    )
    .unwrap();
    let text = String::from_utf8(out).unwrap();
    for entry in builtins().help() {
        let shown = format_help(&entry);
        assert!(text.contains(&shown), "--help lacks {shown}");
        let command = format!("`xiu {}", entry.name.join(" "));
        assert!(doc.contains(&command), "USAGE.md lacks {command}");
    }
    let flags = text
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '-'))
        .filter(|w| w.starts_with("--") && w.len() > 2)
        .chain(["--help", "--version", "-h"]);
    for flag in flags {
        assert!(doc.contains(&format!("`{flag}")), "USAGE.md lacks {flag}");
    }
}
