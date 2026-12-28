//! Sets of letters older than UTF-8, for a server that still writes in one. The terminal itself speaks UTF-8 only: what
//! comes is read into it here, and what is typed is written from it. The tables are those of the page view, so a Xiu
//! without pages has UTF-8 alone.

use xiu_core::telnet::SETS;

#[cfg(feature = "page")]
use encoding_rs::{Decoder, Encoding};

/// The sets that this Xiu has.
pub(crate) fn offered() -> &'static [&'static str] {
    if cfg!(feature = "page") {
        &SETS
    } else {
        &SETS[..1]
    }
}

#[cfg(feature = "page")]
fn table(set: &str) -> Option<&'static Encoding> {
    Encoding::for_label(set.as_bytes()).filter(|table| *table != encoding_rs::UTF_8)
}

/// What comes from the server.
#[derive(Default)]
pub(super) struct Reading {
    /// None for UTF-8, which goes on as it is.
    #[cfg(feature = "page")]
    decoder: Option<Decoder>,
}

impl Reading {
    #[cfg(feature = "page")]
    pub(super) fn of(set: &str) -> Self {
        Self {
            decoder: table(set).map(Encoding::new_decoder_without_bom_handling),
        }
    }

    #[cfg(not(feature = "page"))]
    pub(super) fn of(_: &str) -> Self {
        Self::default()
    }

    /// `bytes` in UTF-8, behind `out`. A letter that is not whole yet waits for its rest.
    #[cfg(feature = "page")]
    pub(super) fn read(&mut self, bytes: &[u8], out: &mut Vec<u8>) {
        let Some(decoder) = &mut self.decoder else {
            out.extend_from_slice(bytes);
            return;
        };
        let Some(most) = decoder.max_utf8_buffer_length(bytes.len()) else {
            return;
        };
        let from = out.len();
        out.resize(from + most, 0);
        let (_, _, written, _) = decoder.decode_to_utf8(bytes, &mut out[from..], false);
        out.truncate(from + written);
    }

    #[cfg(not(feature = "page"))]
    pub(super) fn read(&mut self, bytes: &[u8], out: &mut Vec<u8>) {
        out.extend_from_slice(bytes);
    }
}

/// What is typed.
#[derive(Default)]
pub(super) struct Writing {
    #[cfg(feature = "page")]
    table: Option<&'static Encoding>,
    /// The beginning of a letter whose rest comes with the next bytes.
    #[cfg(feature = "page")]
    begun: Vec<u8>,
}

impl Writing {
    #[cfg(feature = "page")]
    pub(super) fn of(set: &str) -> Self {
        Self {
            table: table(set),
            begun: Vec::new(),
        }
    }

    #[cfg(not(feature = "page"))]
    pub(super) fn of(_: &str) -> Self {
        Self::default()
    }

    /// `bytes` in the server's set. A letter that it has not becomes `?`, and what is no UTF-8 stays as it is.
    #[cfg(feature = "page")]
    pub(super) fn write(&mut self, bytes: &[u8]) -> Vec<u8> {
        let Some(table) = self.table else {
            return bytes.to_vec();
        };
        let mut whole = std::mem::take(&mut self.begun);
        whole.extend_from_slice(bytes);
        let mut out = Vec::with_capacity(whole.len());
        let mut rest = &whole[..];
        while !rest.is_empty() {
            let (good, bad) = match std::str::from_utf8(rest) {
                Ok(good) => (good, None),
                Err(e) => {
                    let (good, _) = rest.split_at(e.valid_up_to());
                    let good = std::str::from_utf8(good).unwrap_or_default();
                    (good, Some(e.error_len()))
                }
            };
            encode(table, good, &mut out);
            rest = &rest[good.len()..];
            match bad {
                None => break,
                Some(None) => {
                    self.begun = rest.to_vec();
                    break;
                }
                Some(Some(n)) => {
                    out.extend_from_slice(&rest[..n]);
                    rest = &rest[n..];
                }
            }
        }
        out
    }

    #[cfg(not(feature = "page"))]
    pub(super) fn write(&mut self, bytes: &[u8]) -> Vec<u8> {
        bytes.to_vec()
    }
}

#[cfg(feature = "page")]
fn encode(table: &'static Encoding, mut text: &str, out: &mut Vec<u8>) {
    use encoding_rs::EncoderResult::{InputEmpty, OutputFull, Unmappable};
    let mut encoder = table.new_encoder();
    let mut part = [0; 1024];
    while !text.is_empty() {
        let (result, read, written) =
            encoder.encode_from_utf8_without_replacement(text, &mut part, true);
        out.extend_from_slice(&part[..written]);
        text = &text[read..];
        match result {
            InputEmpty => break,
            OutputFull => {}
            Unmappable(_) => {
                out.push(b'?');
                encoder = table.new_encoder();
            }
        }
    }
}

#[cfg(all(test, feature = "page"))]
mod tests {
    use super::*;

    fn read(set: &str, parts: &[&[u8]]) -> String {
        let mut reading = Reading::of(set);
        let mut out = Vec::new();
        for part in parts {
            reading.read(part, &mut out);
        }
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn every_set_has_a_table_under_its_own_name_and_leaves_ascii_alone() {
        let plain: Vec<u8> = (0..0x80).collect();
        for set in &SETS[1..] {
            assert_eq!(table(set).unwrap().name().to_ascii_lowercase(), *set);
            assert_eq!(read(set, &[&plain]).as_bytes(), plain, "{set}");
            assert_eq!(Writing::of(set).write(&plain), plain, "{set}");
        }
        assert!(table("utf-8").is_none());
    }

    #[test]
    fn letters_are_read_and_written_in_the_set_also_when_they_come_in_parts() {
        for (set, bytes, text) in [
            ("koi8-r", &b"\xf0\xd2\xc9\xd7\xc5\xd4"[..], "Привет"),
            ("iso-8859-15", b"caf\xe9 \xa4", "café €"),
            ("ibm866", b"\x8f\xe0\xa8", "При"),
            ("shift_jis", b"\x93\xfa\x96\x7b", "日本"),
            ("big5", b"\xa4\xa4\xa4\xe5", "中文"),
        ] {
            assert_eq!(read(set, &[bytes]), text, "{set}");
            let single: Vec<&[u8]> = bytes.chunks(1).collect();
            assert_eq!(read(set, &single), text, "{set}");
            assert_eq!(Writing::of(set).write(text.as_bytes()), bytes, "{set}");
            let mut writing = Writing::of(set);
            let parts = text.as_bytes().chunks(1);
            let parts: Vec<u8> = parts.flat_map(|part| writing.write(part)).collect();
            assert_eq!(parts, bytes, "{set}");
        }
        // UTF-8 is the terminal's own business, broken or not.
        let mut out = Vec::new();
        Reading::of("utf-8").read(b"\xff\xc3", &mut out);
        assert_eq!(out, b"\xff\xc3");
        assert_eq!(Writing::of("utf-8").write(b"\xff\xc3"), b"\xff\xc3");
    }

    #[test]
    fn a_letter_that_the_set_has_not_is_a_question_mark_and_no_utf_8_stays() {
        let mut writing = Writing::of("koi8-r");
        assert_eq!(writing.write("a日b€c".as_bytes()), b"a?b?c");
        assert_eq!(writing.write(b"\x1b[M\xff\x80!"), b"\x1b[M\xff\x80!");
        let long = "日".repeat(5000);
        assert_eq!(writing.write(long.as_bytes()), "?".repeat(5000).as_bytes());
    }
}
