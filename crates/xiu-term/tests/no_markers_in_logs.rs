//! Marker streams: none of what they hold may reach a log. The app's term_logs integration test
//! supplies the trace logger: it already links both log and xiu-term. The terminal package also
//! checks the stream's effects on its own.

use xiu_term::{Config, Event, Term, ViewerAction, input::encode_paste, key_event::RawKey};

// The common prefix catches all plain and decoded markers. Also check the wire spelling of the
// clipboard bytes and the two punctuation bytes that can travel as CSI intermediates.
pub fn assert_no_markers(records: &[String]) {
    assert!(records.iter().any(|r| r.ends_with("capture is active")));
    for marker in ["R1Private", "UjFQcml2YXRlQ2xpcGJvYXJk", "!/"] {
        assert!(
            !records.iter().any(|r| r.contains(marker)),
            "a record carried {marker}"
        );
    }
}

#[test]
pub fn marker_streams_reach_the_encoders_and_parser() {
    let mut t = Term::new(Config::default());
    t.keyboard_owner(true);
    let key = RawKey {
        code: "Unidentified",
        text: Some("R1PrivateKey"),
        pressed: true,
        ..Default::default()
    };
    assert_eq!(t.pty_key(0, &key), b"R1PrivateKey");
    t.advance(b"\x1b[?2004h");
    assert_eq!(
        encode_paste("R1PrivatePaste", &t.input_modes()).unwrap(),
        b"\x1b[200~R1PrivatePaste\x1b[201~"
    );

    t.advance(b"\x1b]0;R1PrivateTitle0\x07");
    assert_eq!(t.take_events(), [Event::Title("R1PrivateTitle0".into())]);
    t.advance(
        concat!(
            "\x1b]2;R1PrivateTitle2\x1b\\",
            "\x1b]9;R1PrivateOsc9\x07",
            "\x1b]1337;File=R1PrivateOsc1337\x07",
            "\x1b]52;c;UjFQcml2YXRlQ2xpcGJvYXJk\x07",
            "\x1b]8;;https://example.invalid/R1PrivateLink\x1b\\X\x1b]8;;\x1b\\",
            "\x1bP$qR1PrivateDcs\x1b\\",
            "\x1b_R1PrivateApc\x1b\\",
            // A CSI's intermediate bytes must be 0x20..=0x2f. Letters would end the CSI.
            "\x1b[12!/zR1PrivateOutput",
        )
        .as_bytes(),
    );
    assert_eq!(
        t.take_events(),
        [
            Event::Title("R1PrivateTitle2".into()),
            Event::Viewer(ViewerAction::Clipboard("R1PrivateClipboard".into())),
        ]
    );
    assert_eq!(t.take_replies(), b"\x1bP0$r\x1b\\");
    assert!(
        t.unsupported()
            .any(|(s, _)| s.intro == b'[' && s.inter == b'!' && s.fin == b'z')
    );
    assert!(t.screen_lines()[0].contains("XR1PrivateOutput"));
}
