use std::time::Duration;

use xiu_command::Status;
use xiu_command::wire::{
    AnswerEncoder, CALL_DEADLINE, CALL_MAX, CHUNK_MAX, Call, Chunk, Decoder, Direction, Error,
    Message, Progress, VERSION, is_late,
};

fn call() -> Call {
    Call {
        args: vec!["scheme".into(), "".into(), "雪".into()],
        tab: Some(0x1234_5678_90ab_cdef),
        folder: vec![0xff, 0, 0x80],
        size: Some((301, 513)),
    }
}

fn field(tag: u8, bytes: &[u8]) -> Vec<u8> {
    let mut field = vec![tag];
    field.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
    field.extend_from_slice(bytes);
    field
}

fn packet(tag: u8, bytes: &[u8]) -> Vec<u8> {
    let mut packet = vec![VERSION];
    packet.extend(field(tag, bytes));
    packet
}

fn decode(direction: Direction, bytes: &[u8], cut: usize) -> Result<Vec<Message>, Error> {
    let mut decoder = Decoder::new(direction);
    let mut messages = Vec::new();
    for mut piece in bytes.chunks(cut) {
        while !piece.is_empty() {
            match decoder.push(piece) {
                Progress::NeedMore => break,
                Progress::Message { message, consumed } => {
                    assert!(consumed > 0);
                    piece = &piece[consumed..];
                    messages.push(message);
                }
                Progress::Refused(error) => return Err(error),
                Progress::Finished => panic!("nonempty input after End accepted"),
            }
        }
    }
    decoder.finish()?;
    assert_eq!(decoder.push(&[]), Progress::Finished);
    Ok(messages)
}

#[test]
fn calls_and_answers_round_trip_across_every_fragment_size() {
    for request in [
        call(),
        Call {
            args: vec![],
            tab: None,
            folder: vec![],
            size: None,
        },
    ] {
        let bytes = request.encode().unwrap();
        for cut in 1..=bytes.len() {
            assert_eq!(
                decode(Direction::Call, &bytes, cut).unwrap(),
                [Message::Call(request.clone())]
            );
        }
    }
    for status in [Status::Done, Status::Failed, Status::Usage, Status::Refused] {
        let mut encoder = AnswerEncoder::default();
        let chunks = [
            Chunk::Out(vec![]),
            Chunk::Err(vec![0, 0xff]),
            Chunk::Out(vec![3]),
            Chunk::End(status),
        ];
        let bytes = chunks
            .iter()
            .flat_map(|chunk| encoder.encode(chunk).unwrap())
            .collect::<Vec<_>>();
        for cut in 1..=bytes.len() {
            let got = decode(Direction::Answer, &bytes, cut).unwrap();
            assert_eq!(got, chunks.clone().map(Message::Chunk));
        }
        assert_eq!(encoder.encode(&Chunk::End(status)), Err(Error::Trailing));
    }
}

#[test]
fn version_tags_and_little_endian_lengths_are_stable() {
    let request = Call {
        args: vec!["v".into()],
        folder: vec![0xff],
        tab: Some(0x1234),
        size: Some((256, 1)),
    };
    assert_eq!(
        request.encode().unwrap(),
        [
            1, 1, 34, 0, 0, 0, 1, 1, 0, 0, 0, b'v', 2, 8, 0, 0, 0, 0x34, 0x12, 0, 0, 0, 0, 0, 0, 3,
            1, 0, 0, 0, 0xff, 4, 4, 0, 0, 0, 0, 1, 1, 0
        ]
    );
    let mut encoder = AnswerEncoder::default();
    assert_eq!(
        encoder.encode(&Chunk::Out(vec![0xab])).unwrap(),
        [1, 2, 1, 0, 0, 0, 0xab]
    );
    assert_eq!(
        encoder.encode(&Chunk::Err(vec![])).unwrap(),
        [3, 0, 0, 0, 0]
    );
    assert_eq!(
        encoder.encode(&Chunk::End(Status::Refused)).unwrap(),
        [4, 1, 0, 0, 0, 4]
    );
}

#[test]
fn exact_call_limit_counts_all_headers() {
    let mut request = Call {
        args: vec![],
        tab: None,
        folder: vec![0; CALL_MAX - 11],
        size: None,
    };
    let bytes = request.encode().unwrap();
    assert_eq!(bytes.len(), CALL_MAX);
    assert_eq!(
        decode(Direction::Call, &bytes, 937).unwrap(),
        [Message::Call(request.clone())]
    );
    request.folder.push(0);
    assert_eq!(request.encode(), Err(Error::Oversize));
    let oversized = packet(1, &field(3, &request.folder));
    assert_eq!(oversized.len(), CALL_MAX + 1);
    assert_eq!(
        Decoder::new(Direction::Call).push(&oversized[..6]),
        Progress::Refused(Error::Oversize)
    );
}

#[test]
fn exact_chunk_limit_counts_only_output_and_is_per_chunk() {
    for (tag, chunk) in [
        (2, Chunk::Out(vec![3; CHUNK_MAX])),
        (3, Chunk::Err(vec![4; CHUNK_MAX])),
    ] {
        let mut encoder = AnswerEncoder::default();
        let mut bytes = encoder.encode(&chunk).unwrap();
        assert_eq!(bytes.len(), CHUNK_MAX + 6);
        bytes.extend(encoder.encode(&chunk).unwrap());
        bytes.extend(encoder.encode(&Chunk::End(Status::Done)).unwrap());
        assert_eq!(
            decode(Direction::Answer, &bytes, bytes.len()).unwrap(),
            [
                Message::Chunk(chunk.clone()),
                Message::Chunk(chunk),
                Message::Chunk(Chunk::End(Status::Done))
            ]
        );
        let oversized = vec![7; CHUNK_MAX + 1];
        let chunk = if tag == 2 {
            Chunk::Out(oversized.clone())
        } else {
            Chunk::Err(oversized.clone())
        };
        assert_eq!(
            AnswerEncoder::default().encode(&chunk),
            Err(Error::Oversize)
        );
        let bytes = packet(tag, &oversized);
        assert_eq!(
            Decoder::new(Direction::Answer).push(&bytes[..6]),
            Progress::Refused(Error::Oversize)
        );
    }
}

#[test]
fn bad_version_tag_overflow_and_wrong_direction_refuse() {
    use Direction::{Answer, Call};
    let cases: &[(Direction, &[u8], Error)] = &[
        (Call, &[2], Error::Version),
        (Answer, &[0], Error::Version),
        (Call, &[1, 1, 0xff, 0xff, 0xff, 0xff], Error::Overflow),
        (Answer, &[1, 2, 0xff, 0xff, 0xff, 0xff], Error::Overflow),
        (Answer, &[1, 1, 0, 0, 0, 0], Error::Tag),
        (Call, &[1, 2, 0, 0, 0, 0], Error::Tag),
        (Answer, &[1, 9, 0, 0, 0, 0], Error::Tag),
    ];
    for &(direction, bytes, error) in cases {
        let mut decoder = Decoder::new(direction);
        assert_eq!(decoder.push(bytes), Progress::Refused(error));
        assert_eq!(decoder.push(&[1]), Progress::Refused(error));
        assert_eq!(decoder.finish(), Err(error));
    }
}

#[test]
fn call_fields_validate_length_shape_and_multiplicity() {
    let folder = field(3, b"");
    let mut fields = field(79, b"this field is optional");
    fields.extend_from_slice(&folder);
    assert!(decode(Direction::Call, &packet(1, &fields), 2).is_ok());
    assert_eq!(
        decode(Direction::Call, &packet(1, &[]), 2),
        Err(Error::MissingFolder)
    );
    let cases = [
        (vec![9, 0], Error::Truncated),
        (vec![9, 3, 0, 0, 0, 1], Error::Truncated),
        (vec![9, 0xff, 0xff, 0xff, 0xff], Error::Overflow),
        (field(1, &[0xff]), Error::InvalidField),
        (field(2, &[0; 7]), Error::InvalidField),
        (field(4, &[0; 3]), Error::InvalidField),
        (folder.clone(), Error::DuplicateField),
        (field(2, &[0; 8]).repeat(2), Error::DuplicateField),
        (field(4, &[0; 4]).repeat(2), Error::DuplicateField),
    ];
    for (bad, error) in cases {
        let mut fields = folder.clone();
        fields.extend(bad);
        assert_eq!(decode(Direction::Call, &packet(1, &fields), 2), Err(error));
    }
}

#[test]
fn end_requires_a_window_status_and_no_trailing_bytes() {
    assert_eq!(
        AnswerEncoder::default().encode(&Chunk::End(Status::NoWindow)),
        Err(Error::InvalidStatus)
    );
    for (payload, error) in [
        (&[][..], Error::InvalidField),
        (&[0, 0], Error::InvalidField),
        (&[3], Error::InvalidStatus),
        (&[5], Error::InvalidStatus),
    ] {
        assert_eq!(
            decode(Direction::Answer, &packet(4, payload), 1),
            Err(error)
        );
    }
    for (direction, mut bytes) in [
        (Direction::Call, call().encode().unwrap()),
        (Direction::Answer, packet(4, &[0])),
    ] {
        let split = bytes.len();
        bytes.push(0x42);
        assert_eq!(
            Decoder::new(direction).push(&bytes),
            Progress::Refused(Error::Trailing)
        );
        assert_eq!(decode(direction, &bytes, split), Err(Error::Trailing));
    }
}

#[test]
fn eof_rejects_every_unfinished_prefix() {
    let mut answer = packet(2, b"output");
    answer.extend(field(4, &[0]));
    for (direction, bytes) in [
        (Direction::Call, call().encode().unwrap()),
        (Direction::Answer, answer),
    ] {
        for end in 0..bytes.len() {
            assert_eq!(
                decode(direction, &bytes[..end], 3),
                Err(Error::Truncated),
                "prefix {end}"
            );
        }
    }
    let mut decoder = Decoder::new(Direction::Answer);
    assert_eq!(decoder.push(&[1, 4, 1]), Progress::NeedMore);
    assert_eq!(decoder.finish(), Err(Error::Truncated));
    assert_eq!(
        decoder.push(&[0, 0, 0, 0]),
        Progress::Refused(Error::Truncated)
    );
}

#[test]
fn deterministic_bit_flips_and_truncations_never_panic() {
    let valid = call().encode().unwrap();
    let mut seed = 0x1234_5678_u32;
    let mut next = || {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        seed as usize
    };
    for offset in 0..valid.len() {
        for bit in 0..8 {
            let mut bytes = valid.clone();
            bytes[offset] ^= 1 << bit;
            let end = next() % (bytes.len() + 1);
            let cut = 1 + next() % bytes.len();
            let _ = decode(Direction::Call, &bytes, cut);
            let _ = decode(Direction::Call, &bytes[..end], cut);
        }
    }
}

#[test]
fn call_deadline_is_inclusive() {
    assert_eq!(CALL_DEADLINE, Duration::from_secs(5));
    assert!(!is_late(CALL_DEADLINE));
    assert!(is_late(CALL_DEADLINE + Duration::from_nanos(1)));
}

#[test]
fn every_call_shape_round_trips() {
    let shapes = [
        Call {
            args: vec![],
            tab: None,
            folder: vec![],
            size: None,
        },
        Call {
            args: vec!["help".into()],
            tab: Some(0),
            folder: b"C:\\".to_vec(),
            size: None,
        },
        Call {
            args: vec![
                "tab".into(),
                "rename".into(),
                "1".into(),
                "雪 \u{202e}".into(),
            ],
            tab: Some(u64::MAX),
            folder: vec![0; 3],
            size: Some((0, u16::MAX)),
        },
        Call {
            args: vec![String::new(); 4],
            tab: None,
            folder: vec![0xff],
            size: Some((80, 24)),
        },
    ];
    for call in shapes {
        let bytes = call.encode().unwrap();
        for cut in [1, 2, 7, bytes.len()] {
            assert_eq!(
                decode(Direction::Call, &bytes, cut).unwrap(),
                [Message::Call(call.clone())],
                "{call:?} cut {cut}"
            );
        }
    }
}

#[test]
fn every_reply_form_and_window_status_round_trips() {
    for status in [Status::Done, Status::Failed, Status::Usage, Status::Refused] {
        let chunks = [
            Chunk::Out(vec![]),
            Chunk::Err(b"usage: x\n".to_vec()),
            Chunk::Out(vec![0, 0xff, b'\n']),
            Chunk::End(status),
        ];
        let mut encoder = AnswerEncoder::default();
        let bytes: Vec<u8> = chunks
            .iter()
            .flat_map(|c| encoder.encode(c).unwrap())
            .collect();
        assert_eq!(
            encoder.encode(&Chunk::Out(vec![])),
            Err(Error::Trailing),
            "nothing after End"
        );
        let want: Vec<Message> = chunks.into_iter().map(Message::Chunk).collect();
        for cut in [1, 3, bytes.len()] {
            assert_eq!(decode(Direction::Answer, &bytes, cut).unwrap(), want);
        }
    }
    let mut encoder = AnswerEncoder::default();
    assert_eq!(
        encoder.encode(&Chunk::End(Status::NoWindow)),
        Err(Error::InvalidStatus)
    );
}

#[test]
fn unknown_call_fields_are_skipped_and_known_order_is_kept() {
    let mut body = field(1, b"a");
    body.extend(field(200, b"future"));
    body.extend(field(1, b"b"));
    body.extend(field(3, b""));
    let bytes = packet(1, &body);
    assert_eq!(
        decode(Direction::Call, &bytes, bytes.len()).unwrap(),
        [Message::Call(Call {
            args: vec!["a".into(), "b".into()],
            tab: None,
            folder: vec![],
            size: None,
        })]
    );
}

#[test]
fn status_codes_outside_the_table_are_refused() {
    for code in 0..=u8::MAX {
        let known = Status::try_from(code);
        assert_eq!(known.is_ok(), code <= 4, "{code}");
        if let Ok(status) = known {
            assert_eq!(status.code(), code);
        }
        let reply = packet(4, &[code]);
        let decoded = decode(Direction::Answer, &reply, reply.len());
        if code <= 4 && code != 3 {
            assert!(decoded.is_ok(), "{code}");
        } else {
            assert_eq!(decoded, Err(Error::InvalidStatus), "{code}");
        }
    }
}

#[test]
fn arbitrary_bytes_never_panic_in_either_direction() {
    let mut seed = 0x9e37_79b9_u32;
    let mut next = || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed
    };
    for _ in 0..4000 {
        let len = (next() % 64) as usize;
        let mut bytes: Vec<u8> = (0..len).map(|_| next() as u8).collect();
        if next() % 2 == 0 && !bytes.is_empty() {
            bytes[0] = VERSION;
        }
        let cut = 1 + (next() as usize) % (len + 1);
        let _ = decode(Direction::Call, &bytes, cut);
        let _ = decode(Direction::Answer, &bytes, cut);
    }
}
