//! HTML's "determining the character encoding" (section 13.2.3.2): which encoding a
//! document's bytes are decoded with, and how sure the parser is of it.

use encoding_rs::Encoding;

/// How sure the parser is of the encoding (the standard's confidence).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Confidence {
    /// A guess (the `<meta>` prescan, or the default): a later `<meta>` that disagrees would
    /// change it (the full parser's "change the encoding").
    Tentative,
    /// From a BOM, the user, or the transport layer.
    Certain,
    /// The input was already text.
    Irrelevant,
}

/// Where the encoding came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EncodingSource {
    Bom,
    UserOverride,
    TransportLayer,
    Prescan,
    Default,
}

/// The encoding chosen for a document's bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EncodingDecision {
    pub encoding: &'static Encoding,
    pub confidence: Confidence,
    pub source: EncodingSource,
}

/// The hook the parser asks for an encoding: the standard's algorithm by default
/// ([`WhatwgSniffer`]); a caller that knows more (a frame's parent document, an archive's
/// record of the original response) supplies its own.
pub trait EncodingSniffer {
    /// Chooses the encoding for `bytes`, given the transport layer's `charset` if it named
    /// one.
    fn sniff(&self, bytes: &[u8], transport_charset: Option<&str>) -> EncodingDecision;
}

/// The standard's algorithm: a BOM; the user's override; the transport layer's `charset`;
/// the `<meta>` prescan of the first 1024 bytes; then the default.
#[derive(Clone, Copy, Debug)]
pub struct WhatwgSniffer {
    pub default: &'static Encoding,
    pub override_encoding: Option<&'static Encoding>,
}

impl EncodingSniffer for WhatwgSniffer {
    fn sniff(&self, bytes: &[u8], transport_charset: Option<&str>) -> EncodingDecision {
        let decided = |encoding, confidence, source| EncodingDecision {
            encoding,
            confidence,
            source,
        };
        if let Some((encoding, _)) = Encoding::for_bom(bytes) {
            return decided(encoding, Confidence::Certain, EncodingSource::Bom);
        }
        if let Some(encoding) = self.override_encoding {
            return decided(encoding, Confidence::Certain, EncodingSource::UserOverride);
        }
        if let Some(encoding) = transport_charset.and_then(|l| Encoding::for_label(l.as_bytes())) {
            return decided(encoding, Confidence::Certain, EncodingSource::TransportLayer);
        }
        if let Some(encoding) = prescan(bytes) {
            return decided(encoding, Confidence::Tentative, EncodingSource::Prescan);
        }
        decided(self.default, Confidence::Tentative, EncodingSource::Default)
    }
}

/// The `charset` parameter of a media type (`text/html; charset="utf-8"` gives `utf-8`).
pub fn charset_from_content_type(content_type: &str) -> Option<String> {
    // Quoted parameter values may contain both semicolons and escaped quotes.
    let mut quoted = false;
    let mut escaped = false;
    let separator = |c| {
        match c {
            _ if escaped => escaped = false,
            '\\' if quoted => escaped = true,
            '"' => quoted = !quoted,
            _ => {}
        }
        c == ';' && !quoted
    };
    content_type.split(separator).skip(1).find_map(|param| {
        let (name, value) = param.split_once('=')?;
        if !name.trim().eq_ignore_ascii_case("charset") {
            return None;
        }
        let value = value.trim();
        if value.contains('\\')
            && let Some(inner) = value.strip_prefix('"').and_then(|s| s.strip_suffix('"'))
        {
            let mut label = String::new();
            let mut chars = inner.chars();
            while let Some(c) = chars.next() {
                label.push(if c == '\\' { chars.next().unwrap_or(c) } else { c });
            }
            return (!label.is_empty()).then_some(label);
        }
        let value = value.trim_matches('"');
        (!value.is_empty()).then(|| value.to_string())
    })
}

fn is_space(b: u8) -> bool {
    matches!(b, 0x09 | 0x0A | 0x0C | 0x0D | 0x20)
}

/// An encoding from a `<meta>`: UTF-16 becomes UTF-8 and x-user-defined windows-1252, as
/// the standard says.
fn meta_encoding(encoding: &'static Encoding) -> &'static Encoding {
    if encoding == encoding_rs::UTF_16BE || encoding == encoding_rs::UTF_16LE {
        encoding_rs::UTF_8
    } else if encoding == encoding_rs::X_USER_DEFINED {
        encoding_rs::WINDOWS_1252
    } else {
        encoding
    }
}

/// The encoding a `<meta>` element asks for as the tree builder reads it (13.2.6.4.4): its
/// `charset` attribute when that names an encoding, otherwise `http-equiv="Content-Type"`
/// with a `content` that names one; UTF-16 becomes UTF-8 and x-user-defined windows-1252,
/// as "change the encoding" says. Whether the parser may change to it is the parser's
/// (only while its confidence is tentative).
pub fn meta_element_encoding(
    charset: Option<&str>,
    http_equiv: Option<&str>,
    content: Option<&str>,
) -> Option<&'static Encoding> {
    let from_charset = charset.and_then(|label| Encoding::for_label(label.as_bytes()));
    let from_pragma = || {
        if http_equiv.is_some_and(|v| v.eq_ignore_ascii_case("content-type")) {
            charset_from_meta_content(content?.as_bytes())
        } else {
            None
        }
    };
    from_charset.or_else(from_pragma).map(meta_encoding)
}

/// The standard's "prescan a byte stream to determine its encoding".
pub fn prescan(bytes: &[u8]) -> Option<&'static Encoding> {
    // Count original bytes before newline normalization. A declaration whose
    // opening '<' is in the first KiB can finish beyond that window.
    let window = &bytes[..bytes.len().min(1024)];
    let mut pos = 0;
    while pos < window.len() {
        let rest = &window[pos..];
        if rest.starts_with(b"<!--") {
            // to the '>' of the first "-->" after the '<' (it may share the opening's dashes)
            pos += 2 + find(&rest[2..], b"-->")? + 3;
            continue;
        }
        let candidate = &bytes[pos..];
        if candidate.len() > 5
            && candidate[..5].eq_ignore_ascii_case(b"<meta")
            && (is_space(candidate[5]) || candidate[5] == b'/')
        {
            pos += 5;
            if let Some(encoding) = meta_charset(bytes, &mut pos)? {
                return Some(encoding);
            }
            continue;
        }
        if rest.len() > 1
            && rest[0] == b'<'
            && (rest[1].is_ascii_alphabetic() || (rest[1] == b'/' && rest.get(2).is_some_and(u8::is_ascii_alphabetic)))
        {
            // a tag: skip its name, then its attributes
            let end = 2 + rest[2..]
                .iter()
                .position(|&b| is_space(b) || matches!(b, b'>' | b'/'))?;

            let name = &rest[1..end];
            pos += end;
            while get_attribute(window, &mut pos)?.is_some() {}
            pos += 1;
            // PLAINTEXT consumes the rest of the document, including any apparent end tag.
            if name.eq_ignore_ascii_case(b"plaintext") {
                return None;
            }
            // In text elements only the matching end tag returns to markup.
            if [
                "title", "style", "script", "textarea", "xmp", "iframe", "noembed", "noframes",
            ]
            .iter()
            .any(|tag| name.eq_ignore_ascii_case(tag.as_bytes()))
            {
                loop {
                    pos += find(&window[pos..], b"</")?;
                    let after = pos + 2 + name.len();
                    if bytes.get(pos + 2..after)?.eq_ignore_ascii_case(name)
                        && (is_space(*bytes.get(after)?) || matches!(bytes[after], b'/' | b'>'))
                    {
                        break;
                    }
                    pos += 2;
                }
            }
            continue;
        }
        if rest.starts_with(b"<!") || rest.starts_with(b"</") || rest.starts_with(b"<?") {
            pos += find(rest, b">")? + 1;
            continue;
        }
        pos += 1;
    }
    None
}

/// The prescan's handling of one `<meta>` element; `None` when the bytes ran out.
fn meta_charset(bytes: &[u8], pos: &mut usize) -> Option<Option<&'static Encoding>> {
    let mut seen: Vec<Vec<u8>> = Vec::new();
    let mut got_pragma = false;
    let mut need_pragma: Option<bool> = None;
    let mut charset: Option<&'static Encoding> = None;
    while let Some((name, value)) = get_attribute(bytes, pos)? {
        if seen.contains(&name) {
            continue;
        }
        match name.as_slice() {
            b"http-equiv" => got_pragma |= value.eq_ignore_ascii_case(b"content-type"),
            b"content" if charset.is_none() => {
                if let Some(encoding) = charset_from_meta_content(&value) {
                    charset = Some(encoding);
                    need_pragma = Some(true);
                }
            }
            b"charset" => {
                charset = Encoding::for_label(&value);
                need_pragma = Some(false);
            }
            _ => {}
        }
        seen.push(name);
    }
    let result = match need_pragma {
        None => None,
        Some(true) if !got_pragma => None,
        _ => charset.map(meta_encoding),
    };
    Some(result)
}

/// The standard's "get an attribute" for the prescan: `Some(None)` at the tag's end,
/// `None` when the bytes ran out.
#[allow(clippy::type_complexity)]
fn get_attribute(bytes: &[u8], pos: &mut usize) -> Option<Option<(Vec<u8>, Vec<u8>)>> {
    let at = |p: usize| bytes.get(p).copied();
    while is_space(at(*pos)?) || at(*pos)? == b'/' {
        *pos += 1;
    }
    if at(*pos)? == b'>' {
        return Some(None);
    }
    let mut name = Vec::new();
    let mut value = Vec::new();
    // the name
    loop {
        let b = at(*pos)?;
        if b == b'=' && !name.is_empty() {
            *pos += 1;
            break;
        }
        if is_space(b) {
            while is_space(at(*pos)?) {
                *pos += 1;
            }
            if at(*pos)? != b'=' {
                return Some(Some((name, value)));
            }
            *pos += 1;
            break;
        }
        if b == b'/' || b == b'>' {
            return Some(Some((name, value)));
        }
        name.push(b.to_ascii_lowercase());
        *pos += 1;
    }
    // the value
    while is_space(at(*pos)?) {
        *pos += 1;
    }
    let b = at(*pos)?;
    if b == b'"' || b == b'\'' {
        loop {
            *pos += 1;
            let c = at(*pos)?;
            if c == b {
                *pos += 1;
                return Some(Some((name, value)));
            }
            value.push(c.to_ascii_lowercase());
        }
    }
    if b == b'>' {
        return Some(Some((name, value)));
    }
    loop {
        let c = at(*pos)?;
        if is_space(c) || c == b'>' {
            return Some(Some((name, value)));
        }
        value.push(c.to_ascii_lowercase());
        *pos += 1;
    }
}

/// The standard's "extracting a character encoding from a meta element", for a `content`
/// attribute's value (`text/html; charset=utf-8`).
fn charset_from_meta_content(content: &[u8]) -> Option<&'static Encoding> {
    let mut pos = 0;
    loop {
        let found = find_ignore_case(&content[pos..], b"charset")?;
        pos += found + b"charset".len();
        let mut p = pos;
        while content.get(p).copied().is_some_and(is_space) {
            p += 1;
        }
        if content.get(p) != Some(&b'=') {
            continue;
        }
        p += 1;
        while content.get(p).copied().is_some_and(is_space) {
            p += 1;
        }
        let rest = &content[p..];
        let first = *rest.first()?;
        let value = if first == b'"' || first == b'\'' {
            let end = rest[1..].iter().position(|&b| b == first)?;
            &rest[1..1 + end]
        } else {
            let end = rest
                .iter()
                .position(|&b| is_space(b) || b == b';')
                .unwrap_or(rest.len());
            &rest[..end]
        };
        return Encoding::for_label(value);
    }
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn find_ignore_case(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|w| w.eq_ignore_ascii_case(needle))
}
