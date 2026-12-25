//! The input stream: bytes decoded, then preprocessed as the standard says (13.2.3.5).

use std::borrow::Cow;

use encoding_rs::{CoderResult, Encoding};

const DECODE_CHUNK_BYTES: usize = 8192;

/// Decodes a document's bytes with the chosen encoding (the Encoding Standard's "decode",
/// which also drops a BOM); malformed sequences become U+FFFD.
pub fn decode(bytes: &[u8], encoding: &'static Encoding) -> String {
    decode_html_with(bytes, encoding, decode_without_bom)
}

pub(crate) fn decode_html_with(
    bytes: &[u8],
    encoding: &'static Encoding,
    decode_body: impl FnOnce(&[u8], &'static Encoding) -> (String, bool),
) -> String {
    let (encoding, skip) = Encoding::for_bom(bytes).unwrap_or((encoding, 0));
    decode_body(&bytes[skip..], encoding).0
}

pub(crate) fn decode_without_bom(bytes: &[u8], encoding: &'static Encoding) -> (String, bool) {
    decode_chunks(bytes.chunks(DECODE_CHUNK_BYTES), encoding)
}

pub(crate) fn decode_chunks<'a>(
    pieces: impl IntoIterator<Item = &'a [u8]>,
    encoding: &'static Encoding,
) -> (String, bool) {
    let mut decoder = encoding.new_decoder_without_bom_handling();
    let mut text = String::new();
    let mut malformed = false;
    let mut output = [0; DECODE_CHUNK_BYTES];
    // A separate final call flushes an incomplete sequence exactly once, even
    // when the input is empty or the last byte falls on a chunk boundary.
    for (mut input, last) in pieces
        .into_iter()
        .map(|piece| (piece, false))
        .chain([(b"".as_slice(), true)])
    {
        loop {
            let (result, read, written, replaced) = decoder.decode_to_utf8(input, &mut output, last);
            text.push_str(std::str::from_utf8(&output[..written]).expect("decoder produces valid UTF-8"));
            malformed |= replaced;
            if result == CoderResult::InputEmpty {
                break;
            }
            input = &input[read..];
        }
    }
    (text, malformed)
}

/// Normalizes newlines: each CR LF pair, and each CR alone, becomes LF.
///
/// The tokenizer reports noncharacters and controls when it consumes them, with positions.
/// Rust strings can only hold Unicode scalar values.
pub fn preprocess(text: &str) -> String {
    normalized(text).into_owned()
}

pub(crate) fn normalized(text: &str) -> Cow<'_, str> {
    if !text.contains('\r') {
        return Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\r' {
            if chars.peek() == Some(&'\n') {
                chars.next();
            }
            out.push('\n');
        } else {
            out.push(c);
        }
    }
    Cow::Owned(out)
}
