//! Names from another computer are somebody's words. Here they become text that hides nothing, and only a name that
//! stays in its folder becomes one of this computer.
use super::source::{Entry, Kind};
use swash::text::Codepoint;

/// The letters used for sorting and for a typed prefix. Decompose first so both
/// a precomposed accent and a separate combining mark have the same effect.
pub(super) fn folded(text: &str) -> impl Iterator<Item = char> + '_ {
    text.chars()
        .flat_map(char::to_lowercase)
        .flat_map(Codepoint::decompose)
        .filter(|c| c.combining_class() == 0)
}

/// The longest text that is shown of one name, in characters.
const LONGEST: usize = 300;

/// Characters that show nothing or turn the ones around them.
fn hides(c: char) -> bool {
    c.is_control()
        || matches!(c,
            '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{115f}' | '\u{1160}' | '\u{17b4}' | '\u{17b5}'
            | '\u{180b}'..='\u{180f}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}' | '\u{2800}' | '\u{3164}' | '\u{fe00}'..='\u{fe0f}' | '\u{feff}'
            | '\u{ffa0}' | '\u{fff0}'..='\u{fffb}' | '\u{1d173}'..='\u{1d17a}'
            | '\u{e0000}'..='\u{e0fff}')
        || (c.is_whitespace() && c != ' ')
}

/// A name as it is shown: what would hide or turn a part of it stands there by its number, and so do bytes that are no
/// text. Rows of spaces, which could push an ending out of sight, are counted.
pub(crate) fn plain(name: &[u8]) -> String {
    let mut out = String::new();
    for piece in name.utf8_chunks() {
        let mut rest = piece.valid();
        while let Some(c) = rest.chars().next() {
            let spaces = rest.len() - rest.trim_start_matches(' ').len();
            let ends = spaces > 0 && (out.is_empty() || spaces == rest.len());
            if spaces > 1 || ends {
                out += &format!("[{spaces} space{}]", if spaces == 1 { "" } else { "s" });
                rest = &rest[spaces..];
                continue;
            }
            if hides(c) {
                out += &format!("[U+{:04X}]", u32::from(c));
            } else {
                out.push(c);
            }
            rest = &rest[c.len_utf8()..];
        }
        for byte in piece.invalid() {
            out += &format!("[{byte:02X}]");
        }
    }
    if out.chars().count() <= LONGEST {
        return out;
    }
    // The end says what a file is, so it is the middle that goes.
    let all: Vec<char> = out.chars().collect();
    let half = LONGEST / 2;
    let (start, end) = (&all[..half], &all[all.len() - half..]);
    start.iter().chain(&['…']).chain(end).collect()
}

/// Words of another computer, on one line and not longer than `most` characters.
pub(crate) fn told(words: &str, most: usize) -> String {
    let words = words.split_whitespace().collect::<Vec<_>>().join(" ");
    plain(words.as_bytes()).chars().take(most).collect()
}

/// Whether `name` can be one step of a path at all. The other computer names what is in a folder: with a `/` or `..`
/// it would name something else.
pub(crate) fn is_step(name: &[u8]) -> bool {
    !name.is_empty() && name != b"." && name != b".." && !name.iter().any(|b| matches!(b, b'/' | 0))
}

const ODD: &str = "its name has characters that cannot be used there";

/// Why a file cannot have this name in a place, `windows` by whose rules. No name is changed in silence.
pub(crate) fn refused(name: &[u8], windows: bool) -> Option<&'static str> {
    if !is_step(name) {
        return Some("its name leads out of the folder");
    }
    if name.len() > 255 {
        return Some("its name is too long");
    }
    // Also where the system would take it: a line of a list or of a protocol ends there.
    if name.iter().any(|b| *b < 0x20 || *b == 0x7f) {
        return Some(ODD);
    }
    if !windows {
        return None;
    }
    let Ok(text) = std::str::from_utf8(name) else {
        return Some(ODD);
    };
    if text.contains(['\\', ':', '*', '?', '"', '<', '>', '|']) {
        return Some(ODD);
    }
    if text.ends_with(['.', ' ']) {
        return Some("its name ends in a dot or a space, which Windows leaves out");
    }
    let stem = text.split('.').next().unwrap_or(text).trim_end();
    let stem = stem.to_uppercase();
    let numbered = |device: &str| {
        let digit = stem.strip_prefix(device);
        digit.is_some_and(|d| {
            matches!(d, "0" | "¹" | "²" | "³") || matches!(d.as_bytes(), [b'1'..=b'9'])
        })
    };
    let device = matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    );
    (device || numbered("COM") || numbered("LPT")).then_some("its name means a device on Windows")
}

/// The ending of a name in small letters, without its dot.
pub(crate) fn ending(name: &[u8]) -> String {
    let text = String::from_utf8_lossy(name);
    match text.trim_end_matches([' ', '.']).rsplit_once('.') {
        Some((before, end)) if !before.is_empty() => end.to_lowercase(),
        _ => String::new(),
    }
}

/// Endings that Windows starts, or that something on it does.
const PROGRAMS: [&str; 55] = [
    "pyw",
    "jnlp",
    "xll",
    "wsc",
    "mst",
    "msixbundle",
    "appxbundle",
    "exe",
    "com",
    "scr",
    "pif",
    "bat",
    "cmd",
    "msi",
    "msp",
    "msix",
    "appx",
    "appinstaller",
    "ps1",
    "psm1",
    "ps1xml",
    "vbs",
    "vbe",
    "js",
    "jse",
    "wsf",
    "wsh",
    "hta",
    "cpl",
    "dll",
    "sys",
    "reg",
    "lnk",
    "url",
    "scf",
    "inf",
    "jar",
    "gadget",
    "application",
    "chm",
    "hlp",
    "msc",
    "settingcontent-ms",
    "library-ms",
    "search-ms",
    "diagcab",
    "iso",
    "img",
    "vhd",
    "vhdx",
    "sh",
    "run",
    "desktop",
    "appimage",
    "deb",
];
const PICTURES: [&str; 5] = ["png", "jpg", "jpeg", "gif", "svg"];
const TEXTS: [&str; 34] = [
    "txt",
    "md",
    "log",
    "csv",
    "tsv",
    "json",
    "toml",
    "yaml",
    "yml",
    "xml",
    "ini",
    "cfg",
    "conf",
    "rs",
    "c",
    "h",
    "cpp",
    "hpp",
    "py",
    "go",
    "java",
    "ts",
    "css",
    "sql",
    "tex",
    "diff",
    "patch",
    "lock",
    "srt",
    "nfo",
    "me",
    "gitignore",
    "env",
    "rst",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Sort {
    Folder,
    Link,
    Other,
    Program,
    Page,
    Picture,
    Text,
    /// Nothing that Xiu knows.
    File,
}

/// What something is, by its kind and the last ending of its name.
pub(crate) fn sort(entry: &Entry) -> Sort {
    match entry.kind {
        Kind::Folder => return Sort::Folder,
        Kind::Link => return Sort::Link,
        Kind::Other => return Sort::Other,
        Kind::File => {}
    }
    let end = ending(&entry.name);
    let is = |all: &[&str]| all.contains(&end.as_str());
    // On Unix the name does not say it, the rights do.
    if is(&PROGRAMS) || (entry.rights.is_some_and(|r| r & 0o111 != 0) && end.is_empty()) {
        Sort::Program
    } else if is(&["html", "htm", "xhtml"]) {
        Sort::Page
    } else if is(&PICTURES) {
        Sort::Picture
    } else if is(&TEXTS) || (end.is_empty() && !entry.name.starts_with(b".")) {
        Sort::Text
    } else {
        Sort::File
    }
}

/// The word for what something is. It says the true ending, also behind one that looks like another.
pub(crate) fn sort_words(entry: &Entry) -> String {
    let end = plain(ending(&entry.name).as_bytes());
    let word = match sort(entry) {
        Sort::Folder => return "Folder".into(),
        Sort::Link => return "Link".into(),
        Sort::Other => return "Device".into(),
        Sort::Program => "Program",
        Sort::Page => "Page",
        Sort::Picture => "Picture",
        Sort::Text => "Text",
        Sort::File => "File",
    };
    let odd = if !end.is_ascii() {
        ", odd ending"
    } else if sort(entry) == Sort::Program && doubled(&entry.name) {
        ", two endings"
    } else {
        ""
    };
    match end.is_empty() {
        true => word.into(),
        false => format!("{word} (.{end}{odd})"),
    }
}

/// `holiday.jpg.exe`: before the last ending stands another one that people know.
fn doubled(name: &[u8]) -> bool {
    let text = String::from_utf8_lossy(name);
    let Some((before, _)) = text.trim_end_matches([' ', '.']).rsplit_once('.') else {
        return false;
    };
    let inner = ending(before.as_bytes());
    let known = [
        "pdf", "doc", "docx", "xls", "xlsx", "ppt", "pptx", "zip", "mp3", "mp4", "avi",
    ];
    let html = ["html", "htm"];
    let inner = inner.as_str();
    known.contains(&inner)
        || html.contains(&inner)
        || PICTURES.contains(&inner)
        || TEXTS.contains(&inner)
}

/// `name` with a number before its ending: `a (2).txt`.
pub(crate) fn numbered(name: &[u8], number: usize) -> Vec<u8> {
    let at = name.iter().rposition(|b| *b == b'.').filter(|at| *at > 0);
    let (stem, end) = name.split_at(at.unwrap_or(name.len()));
    [stem, format!(" ({number})").as_bytes(), end].concat()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(name: &str) -> Entry {
        Entry {
            name: name.into(),
            kind: Kind::File,
            size: None,
            time: None,
            rights: None,
            hidden: false,
        }
    }

    #[test]
    fn what_hides_or_turns_a_name_is_seen() {
        for (name, shown) in [
            (&b"plain name.txt"[..], "plain name.txt"),
            ("Größe 日本.txt".as_bytes(), "Größe 日本.txt"),
            ("photo\u{202e}gpj.exe".as_bytes(), "photo[U+202E]gpj.exe"),
            (b"a\x1b[31m\n.txt", "a[U+001B][31m[U+000A].txt"),
            (b"a.txt        .exe", "a.txt[8 spaces].exe"),
            (b" a ", "[1 space]a[1 space]"),
            (b"a\xffb", "a[FF]b"),
            ("a\u{200b}\u{a0}b".as_bytes(), "a[U+200B][U+00A0]b"),
        ] {
            assert_eq!(plain(name), shown);
        }
        let long = [&[b'a'; 9000][..], b".exe"].concat();
        assert!(plain(&long).ends_with(".exe") && plain(&long).chars().count() == LONGEST + 1);
        assert_eq!(told("no\r\n  such \u{7}file", 12), "no such [U+0");
    }

    #[test]
    fn no_name_leads_out_of_its_folder_or_to_a_device() {
        for name in ["..", ".", "", "../a", "a/b", "/etc/passwd", "a\0b"] {
            assert!(refused(name.as_bytes(), false).is_some(), "{name:?}");
        }
        for name in [
            "..\\a", "C:a", "a:stream", "a\\b", "CON", "con.txt", "NUL .txt", "com1", "LPT9.a",
            "COM¹", "a.", "a ", "a?b", "conout$", "a|b",
        ] {
            assert!(refused(name.as_bytes(), true).is_some(), "{name:?}");
            assert_eq!(refused(name.as_bytes(), false), None, "{name:?}");
        }
        for name in ["a\nb", "a\rDELE b"] {
            assert!(refused(name.as_bytes(), false).is_some(), "{name:?}");
        }
        for name in ["a.txt", "console", "COM10", "…", "..a", ".bashrc", "a b"] {
            assert_eq!(refused(name.as_bytes(), true), None, "{name:?}");
        }
        assert!(refused(b"a\xff", true).is_some() && refused(b"a\xff", false).is_none());
        assert!(refused(&[b'a'; 256], false).is_some());
    }

    #[test]
    fn the_last_ending_says_what_a_file_is() {
        for (name, word) in [
            ("a.txt", "Text (.txt)"),
            ("holiday.jpg.exe", "Program (.exe, two endings)"),
            ("report.PDF.scr  ", "Program (.scr, two endings)"),
            ("tool-1.2.exe", "Program (.exe)"),
            ("a.\u{435}x\u{435}", "File (.\u{435}x\u{435}, odd ending)"),
            ("a.tx\u{202e}t", "File (.tx[U+202E]t)"),
            ("a.png", "Picture (.png)"),
            ("index.html", "Page (.html)"),
            ("a.zip", "File (.zip)"),
            ("README", "Text"),
        ] {
            assert_eq!(sort_words(&file(name)), word, "{name}");
        }
        let run = Entry {
            rights: Some(0o755),
            ..file("configure")
        };
        assert_eq!(sort(&run), Sort::Program);
    }

    #[test]
    fn a_number_stands_before_the_ending() {
        assert_eq!(numbered(b"a.b.txt", 2), b"a.b (2).txt");
        assert_eq!(numbered(b"folder", 3), b"folder (3)");
        assert_eq!(numbered(b".bashrc", 2), b".bashrc (2)");
    }
}
