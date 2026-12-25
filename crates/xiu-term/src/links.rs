//! What Xiu does with a link a program wrote: a program writes both a link's text and its target, so only `http` and
//! `https` addresses open, a `file:` link reveals its folder and never runs the file, and every other scheme is
//! refused.

/// A link's address at most this long.
pub const URI_MAX: usize = 2048;

/// Find the printed HTTP(S) URL containing a byte in a row of text.
pub(crate) fn url_at(text: &str, at: usize) -> Option<&str> {
    let delimiter = |c: char| {
        c.is_whitespace()
            || c.is_control()
            || NEVER_IN_URI.contains(&c)
            || matches!(c, '\'' | '‘' | '’' | '“' | '”' | '«' | '»')
    };
    let mut i = 0;
    while i <= at && i < text.len() {
        let tail = &text[i..];
        let prefix = [b"https://".as_slice(), b"http://"].into_iter().find(|p| {
            tail.as_bytes()
                .get(..p.len())
                .is_some_and(|s| s.eq_ignore_ascii_case(p))
        });
        if let Some(prefix) = prefix
            && !text[..i].ends_with(|c: char| c.is_alphanumeric() || c == '_')
        {
            let rest = &tail[prefix.len()..];
            let mut brackets = Vec::new();
            let mut end = rest.len();
            for (j, ch) in rest.char_indices() {
                if delimiter(ch) {
                    end = j;
                    break;
                }
                match ch {
                    '(' => brackets.push((j, ')')),
                    '[' => brackets.push((j, ']')),
                    ')' | ']' if brackets.last().is_some_and(|&(_, close)| close == ch) => {
                        brackets.pop();
                    }
                    ')' | ']' => {
                        end = j;
                        break;
                    }
                    _ => {}
                }
            }
            let balanced = brackets.first().map_or(end, |&(j, _)| j);
            let rest = rest[..balanced].trim_end_matches(['.', ',', ';', ':', '!', '?', '…']);
            let host = rest.split(['/', '#', '?']).next().unwrap_or("");
            let len = prefix.len() + rest.len();
            if !host.is_empty() && len <= URI_MAX {
                if at < i + len {
                    return Some(&tail[..len]);
                }
                i += len;
                continue;
            }
        }
        i += tail.chars().next()?.len_utf8();
    }
    None
}

/// The web addresses in a text: printed ones as [`url_at`] finds them, and `www.` names without a scheme (told with
/// one).
pub(crate) fn addresses(text: &str) -> Vec<String> {
    let begins = |at: usize, word: &str| {
        text.as_bytes()[at..]
            .get(..word.len())
            .is_some_and(|s| s.eq_ignore_ascii_case(word.as_bytes()))
    };
    let mut found = Vec::new();
    let mut end = 0;
    for (at, _) in text.char_indices() {
        let inside =
            |marks: &str| text[..at].ends_with(|c: char| c.is_alphanumeric() || marks.contains(c));
        if at < end {
            continue;
        }
        if begins(at, "http") && !inside("_") {
            if let Some(url) = url_at(&text[at..], 0) {
                end = at + url.len();
                found.push(url.to_owned());
            }
        } else if begins(at, "www.") && !inside("_-./@:") {
            const SCHEME: &str = "http://";
            let name = format!("{SCHEME}{}", &text[at..]);
            if let Some(url) =
                url_at(&name, 0).filter(|url| url.len() > SCHEME.len() + "www.".len())
            {
                end = at + url.len() - SCHEME.len();
                found.push(url.to_owned());
            }
        }
    }
    found
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LinkAction {
    /// Browser candidate. The viewer alone decides whether to follow it.
    Open(String),
    /// Reveal this path's folder with the file selected; never open or run it.
    Reveal(String),
    /// Refused, said in the tab.
    Refuse(&'static str),
}

/// Characters RFC 3986 never allows in an address.
const NEVER_IN_URI: &[char] = &['<', '>', '"', '`', '{', '}', '|', '\\', '^'];

/// The rule for `uri`. `wsl` when the tab is a WSL tab: a path under `/mnt/<drive>/` is translated to Windows', any
/// other is refused. `this_host` is this machine's name, as the caller knows it (`judge` does no I/O): a `file:` link
/// naming any other host is refused.
pub fn judge(uri: &str, wsl: bool, this_host: &str) -> LinkAction {
    if uri.len() > URI_MAX {
        return LinkAction::Refuse("the address is longer than 2 KiB");
    }
    if uri.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return LinkAction::Refuse("the address holds control characters or spaces");
    }
    if uri.contains(NEVER_IN_URI) {
        return LinkAction::Refuse("the address holds characters no address may hold");
    }
    let Some((scheme, rest)) = uri.split_once(':') else {
        return LinkAction::Refuse("the address names no scheme");
    };
    match scheme.to_ascii_lowercase().as_str() {
        "http" | "https" => {
            let Some(after) = rest.strip_prefix("//") else {
                return LinkAction::Refuse("the address is not absolute");
            };
            let host = after.split(['/', '?', '#']).next().unwrap_or("");
            if host.contains('@') {
                // `https://bank.example@evil.example/` opens evil.example
                return LinkAction::Refuse("the address names a user before its host");
            }
            let name = host.split(':').next().unwrap_or("");
            if name.is_empty() {
                return LinkAction::Refuse("the address has no host");
            }
            LinkAction::Open(uri.to_string())
        }
        "file" => {
            // file:///path, or file://host/path when the host is this machine (`ls --hyperlink` writes its name)
            let (host, path) = match rest.strip_prefix("//") {
                Some(r) => match r.find('/') {
                    Some(i) => (&r[..i], &r[i..]),
                    None => (r, ""),
                },
                None => ("", rest),
            };
            if !(host.is_empty()
                || host.eq_ignore_ascii_case("localhost")
                || (!this_host.is_empty() && host.eq_ignore_ascii_case(this_host)))
            {
                return LinkAction::Refuse("the file link names another machine");
            }
            let path = percent_decode(path);
            if path.is_empty() {
                return LinkAction::Refuse("the file link names no path");
            }
            if path.chars().any(|c| c.is_control()) {
                return LinkAction::Refuse("the file link's path holds control characters");
            }
            // two separators begin a UNC path (`\\host\share`, `\\?\`, `\\.\`): showing it connects to that
            // host and, on Windows, offers it the account's credentials
            let sep = |b: &u8| *b == b'/' || *b == b'\\';
            if path
                .as_bytes()
                .get(..2)
                .is_some_and(|two| two.iter().all(sep))
            {
                return LinkAction::Refuse("the file link names another machine");
            }
            if wsl {
                let p = path.strip_prefix("/mnt/");
                match p.and_then(|p| {
                    let mut it = p.splitn(2, '/');
                    let drive = it.next()?;
                    (drive.len() == 1 && drive.chars().all(|c| c.is_ascii_alphabetic())).then(
                        || {
                            format!(
                                "{}:\\{}",
                                drive.to_ascii_uppercase(),
                                it.next().unwrap_or("").replace('/', "\\")
                            )
                        },
                    )
                }) {
                    Some(win) => LinkAction::Reveal(win),
                    None => LinkAction::Refuse(
                        "a WSL path outside /mnt/<drive>/ cannot be shown from Windows",
                    ),
                }
            } else {
                LinkAction::Reveal(path)
            }
        }
        _ => LinkAction::Refuse("links of this scheme are not opened"),
    }
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && i + 2 < b.len()
            && b[i + 1].is_ascii_hexdigit()
            && b[i + 2].is_ascii_hexdigit()
        {
            let d = |c: u8| (c as char).to_digit(16).unwrap_or(0) as u8;
            out.push(d(b[i + 1]) * 16 + d(b[i + 2]));
            i += 3;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_http_and_https_open() {
        assert_eq!(
            judge("https://example.com/a?b#c", false, ""),
            LinkAction::Open("https://example.com/a?b#c".into())
        );
        assert!(matches!(judge("HTTP://h", false, ""), LinkAction::Open(_)));
        for bad in [
            "javascript:alert(1)",
            "data:text/html,x",
            "blob:https://h/x",
            "search-ms:query=x",
            "ms-msdt:/id",
            "https:/nohost",
            "https:///path",
            "https://h/a b",
            "https://h/\u{7}",
            "noscheme",
        ] {
            assert!(
                matches!(judge(bad, false, ""), LinkAction::Refuse(_)),
                "{bad}"
            );
        }
        let long = format!("https://h/{}", "a".repeat(URI_MAX));
        assert!(matches!(judge(&long, false, ""), LinkAction::Refuse(_)));
    }

    #[test]
    fn file_links_reveal_never_open() {
        assert_eq!(
            judge("file:///tmp/a%20b.exe", false, ""),
            LinkAction::Reveal("/tmp/a b.exe".into())
        );
        assert_eq!(
            judge("file://host/home/u/x", false, "HOST"),
            LinkAction::Reveal("/home/u/x".into())
        );
        assert_eq!(
            judge("file://localhost/home/u/x", false, ""),
            LinkAction::Reveal("/home/u/x".into())
        );
        assert_eq!(judge("file:///", false, ""), LinkAction::Reveal("/".into()));
        assert_eq!(
            judge("file:///mnt/c/Users/x.lnk", true, ""),
            LinkAction::Reveal("C:\\Users\\x.lnk".into())
        );
        assert!(matches!(
            judge("file:///home/u/x", true, ""),
            LinkAction::Refuse(_)
        ));
    }

    /// A `file:` link never reaches another machine, by its host or by a UNC path, however written.
    #[test]
    fn file_links_never_reach_another_machine() {
        for uri in [
            "file:////evil.example/share/x",
            "file:///%5C%5Cevil.example%5Cshare%5Cx",
            "file:///%2F%2Fevil.example/share/x",
            "file:///%5C/evil.example/share/x",
            "file://evil.example/share/x",
            "file://evil.example",
        ] {
            assert!(
                matches!(judge(uri, false, "this-pc"), LinkAction::Refuse(_)),
                "{uri}: {:?}",
                judge(uri, false, "this-pc")
            );
        }
        assert_eq!(
            judge("file://this-pc/home/x", false, "this-pc"),
            LinkAction::Reveal("/home/x".into())
        );
        // the path is checked again after decoding
        assert!(matches!(
            judge("file:///tmp/a%0Ab", false, ""),
            LinkAction::Refuse(_)
        ));
        assert!(matches!(
            judge("file:///tmp/a%00b", false, ""),
            LinkAction::Refuse(_)
        ));
    }

    /// No user before the host, and none of the characters RFC 3986 never allows.
    #[test]
    fn addresses_with_a_user_or_forbidden_characters_are_refused() {
        for bad in [
            "https://bank.example@evil.example/",
            "https://u:p@h/",
            "https://h/<script>",
            "https://h/a\"b",
            "https://h/a`b",
            "https://h/{x}",
            "https://h/a|b",
            "https://h/a\\b",
            "https://h/a^b",
        ] {
            assert!(
                matches!(judge(bad, false, ""), LinkAction::Refuse(_)),
                "{bad}"
            );
        }
        assert!(matches!(
            judge("https://h/a?b=c&d=%7Ce#f", false, ""),
            LinkAction::Open(_)
        ));
    }
}
