//! A shell's line editor in a Xiu tab, no hooks installed. The tests replay bytes only.
//!
//! Real captures, in `shell/` (the frame form of [`xiu_term::recording`], frame numbers for times):
//! - `bash.jsonl`: GNU bash 5.2.21 with its readline 8.2, `--norc --noprofile`, TERM=xterm-256color, C.UTF-8, in a
//!   Linux pty (WSL).
//! - `psreadline.jsonl`: Windows PowerShell 5.1 with PSReadLine 2.0.0, `-NoProfile`, in Windows' own ConPTY (conhost
//!   10.0.26100), so these are conhost's bytes for what PSReadLine draws.
//!
//! bash had an empty home; PowerShell ran without a profile and with its history file off. Both had a neutral prompt
//! and a folder of files made for the recording. The recorder's notes about the machine are left out. Transcripts
//! written from documentation stand in the tests that use them, and say so.
//!
//! What a checkpoint must show is written here from the keys typed: the last lines as the shell means them, whole,
//! with `|` for the cursor (`¦`: the pending wrap after the last column). The tests lay these lines out themselves.

use xiu_term::cell::flags;
use xiu_term::input::{Mods, encode_paste, paste_asks};
use xiu_term::key_event::RawKey;
use xiu_term::recording::{Frame, read_frame};
use xiu_term::select::{NoSubst, Point, SelKind};
use xiu_term::{Config, TabKind, Term};

/// conhost gives a combining mark a column of its own (`xiu_term::width`).
fn width(c: char, kind: TabKind) -> usize {
    match c {
        '\u{300}'..='\u{36f}' => usize::from(kind == TabKind::ConptyInbox),
        '\u{3000}'..='\u{9fff}' => 2,
        _ => 1,
    }
}

/// Every row of the history and the screen: its text and whether it wraps into the next.
fn rows(t: &Term) -> Vec<(String, bool)> {
    let mut out: Vec<_> = (t.first_line()..=t.last_line())
        .map(|line| {
            let mut s = String::new();
            let wrapped = t.row_text(line, 0..usize::MAX, &NoSubst, &mut s);
            (s.trim_end().to_string(), wrapped)
        })
        .collect();
    let cursor = t.scrollback().len() + t.cursor().row;
    while out.len() > cursor + 1 && out.last().is_some_and(|r| r.0.is_empty()) {
        out.pop();
    }
    // a wrap into nothing: PSReadLine's spaces went over the edge
    out.last_mut().unwrap().1 = false;
    out
}

/// All of it as copy gives it.
fn copied(t: &mut Term) -> String {
    let (first, last) = (t.first_line(), t.last_line());
    let col = t.cols() - 1;
    t.select_start(
        Point {
            line: first,
            col: 0,
        },
        SelKind::Chars,
    );
    t.select_extend(Point { line: last, col });
    let text = t.selection_text().unwrap();
    t.clear_selection();
    text.trim_end().to_string()
}

/// The rows `lines` take on a screen `cols` wide, and the cursor's row, column and pending wrap.
fn laid_out(
    lines: &str,
    cols: usize,
    kind: TabKind,
) -> (Vec<(String, bool)>, (usize, usize, bool)) {
    let mut out = Vec::new();
    let mut cursor = None;
    for line in lines.split('\n') {
        let (mut row, mut col) = (String::new(), 0);
        for c in line.chars() {
            match c {
                '|' if col == cols => {
                    out.push((std::mem::take(&mut row), true));
                    col = 0;
                    cursor = Some((out.len(), 0, false));
                }
                '|' => cursor = Some((out.len(), col, false)),
                '¦' => {
                    assert_eq!(col, cols, "not at the edge: {line}");
                    cursor = Some((out.len(), cols - 1, true));
                }
                c => {
                    if col + width(c, kind) > cols {
                        // before a letter that wraps the cursor is at the letter, not in the gap it left
                        if cursor == Some((out.len(), col, false)) {
                            cursor = Some((out.len() + 1, 0, false));
                        }
                        out.push((std::mem::take(&mut row), true));
                        col = 0;
                    }
                    row.push(c);
                    col += width(c, kind);
                }
            }
        }
        out.push((row, false));
    }
    for r in &mut out {
        r.0.truncate(r.0.trim_end().len());
    }
    (out, cursor.expect("a cursor"))
}

/// The screen, the wrap marks, the cursor and copy against `want`.
fn compare(t: &mut Term, kind: TabKind, want: &str) -> Result<(), String> {
    let (want_rows, (row, col, pending)) = laid_out(want, t.cols(), kind);
    let have = rows(t);
    let from = have.len().saturating_sub(want_rows.len());
    let c = *t.cursor();
    let at = (
        (t.scrollback().len() + c.row) as isize - from as isize,
        c.col,
        c.pending,
    );
    let text = want.replace(['|', '¦'], "");
    let copy = copied(t);
    let whole = copy == text.trim_end() || copy.ends_with(&format!("\n{}", text.trim_end()));
    if have[from..] == want_rows && at == (row as isize, col, pending) && whole {
        return Ok(());
    }
    Err(format!(
        "want {want_rows:?}\n cursor {:?}\nhave {:?}\n cursor {at:?}\ncopy {copy:?}\n",
        (row, col, pending),
        &have[from.saturating_sub(1)..],
    ))
}

/// Replays a recording, its reads as they came or a byte at a time, and compares every checkpoint in `want`:
/// a session's name, then its checkpoints in the recording's order.
fn replay(recording: &str, bytewise: bool, want: &[(&str, &[(&str, &str)])]) {
    let mut input = recording.as_bytes();
    let mut term: Option<Term> = None;
    let mut kind = TabKind::Program;
    let mut size = (0, 0);
    let mut sessions = want.iter();
    let mut session = "";
    let mut points: std::slice::Iter<(&str, &str)> = [].iter();
    let mut failed = Vec::new();
    while let Some(Frame { kind: k, data }) = read_frame(&mut input).unwrap() {
        let dims = |s: &str| {
            let (c, r) = s.split_once('x').unwrap();
            (c.parse().unwrap(), r.parse().unwrap())
        };
        match k.as_str() {
            "b" => {
                let text = str::from_utf8(&data).unwrap();
                let (host, s) = text.split_once(' ').unwrap();
                size = dims(s);
                kind = match host {
                    "inbox" => TabKind::ConptyInbox,
                    _ => TabKind::Program,
                };
                term = Some(Term::new(Config {
                    cols: size.0,
                    rows: size.1,
                    kind,
                    ..Default::default()
                }));
            }
            "o" => {
                let t = term.as_mut().unwrap();
                if bytewise {
                    data.iter().for_each(|b| t.advance(&[*b]));
                } else {
                    t.advance(&data);
                }
            }
            "r" => {
                size = dims(str::from_utf8(&data).unwrap());
                term.as_mut().unwrap().resize(size.0, size.1);
            }
            "n" => {
                let note = str::from_utf8(&data).unwrap();
                if let Some(name) = note.strip_prefix("session ") {
                    assert_eq!(points.next(), None, "{session}");
                    let next = sessions.next().unwrap();
                    assert_eq!(next.0, name);
                    session = next.0;
                    points = next.1.iter();
                    continue;
                }
                let (name, lines) = points.next().unwrap_or_else(|| panic!("{session}: {note}"));
                assert_eq!(*name, note, "{session}");
                if let Err(e) = compare(term.as_mut().unwrap(), kind, lines) {
                    failed.push(format!("{session}/{note} ({kind:?} {size:?})\n{e}"));
                }
            }
            "i" => {}
            _ => panic!("unexpected frame"),
        }
    }
    assert_eq!(points.next(), None, "{session}");
    assert_eq!(sessions.next(), None);
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

/// The keys of each checkpoint are its `i` frames in the recording.
/// The keys of each checkpoint are its `i` frames in the recording.
/// The keys of each checkpoint are its `i` frames in the recording.
/// The keys of each checkpoint are its `i` frames in the recording.
/// The keys of each checkpoint are its `i` frames in the recording.
const BASH: &[(&str, &[(&str, &str)])] = &[
    (
        "edit",
        &[
            ("start", "$ |"),
            (
                "typed",
                "$ echo alpha bravo charlie delta echo foxtrot golf|",
            ),
            (
                "home",
                "$ |echo alpha bravo charlie delta echo foxtrot golf",
            ),
            ("end", "$ echo alpha bravo charlie delta echo foxtrot golf|"),
            (
                "word-left",
                "$ echo alpha bravo charlie delta echo foxtrot |golf",
            ),
            (
                "word-left-3",
                "$ echo alpha bravo charlie delta |echo foxtrot golf",
            ),
            (
                "word-right",
                "$ echo alpha bravo charlie delta echo| foxtrot golf",
            ),
            (
                "word-rubout",
                "$ echo alpha bravo charlie delta | foxtrot golf",
            ),
            ("word-delete", "$ echo alpha bravo charlie delta | golf"),
            ("insert-middle", "$ echo alpha bravo charlie delta XY| golf"),
            ("rubout-middle", "$ echo alpha bravo charlie delta| golf"),
            ("delete-head", "$ |alpha bravo charlie delta golf"),
            ("yank", "$ echo foxtrot|alpha bravo charlie delta golf"),
            ("kill-head", "$ |alpha bravo charlie delta golf"),
            ("kill-all", "$ |"),
        ],
    ),
    (
        "edge",
        &[
            ("start", "$ |"),
            ("edge-19", "$ echo 123456789012|"),
            ("edge-20", "$ echo 1234567890123|"),
            ("edge-21", "$ echo 12345678901234|"),
            ("edge-back-20", "$ echo 1234567890123|"),
            ("edge-back-19", "$ echo 123456789012|"),
            ("edge-home", "$ |echo 12345678901234567"),
            ("edge-insert-home", "$ Z|echo 12345678901234567"),
            ("edge-delete-home", "$ |echo 12345678901234567"),
            ("edge-delete-five", "$ |12345678901234567"),
            ("edge-ctrl-c", "$ ^C345678901234567\n$ |"),
            (
                "edge-four-rows",
                "$ echo aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa|",
            ),
            (
                "edge-four-home",
                "$ |echo aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            ),
            ("edge-kill-rows", "$ |"),
        ],
    ),
    (
        "history",
        &[
            ("start", "$ |"),
            (
                "ran-long",
                "$ echo one two three four five six seven eight\none two three four five six seven eight\n$ |",
            ),
            (
                "ran-short",
                "one two three four five six seven eight\n$ echo hi\nhi\n$ |",
            ),
            ("up-short", "hi\n$ echo hi|"),
            (
                "up-long",
                "hi\n$ echo one two three four five six seven eight|",
            ),
            ("down-short", "hi\n$ echo hi|"),
            ("down-empty", "hi\n$ |"),
            ("search-open", "hi\n(reverse-i-search)`': |"),
            (
                "search-found",
                "hi\n(reverse-i-search)`thr': echo one two |three four five six seven eight",
            ),
            (
                "search-taken",
                "hi\n$ echo one two t|hree four five six seven eight",
            ),
            (
                "ctrl-c",
                "hi\n$ echo one two t^Cee four five six seven eight\n$ |",
            ),
            ("search-failed", "(failed reverse-i-search)`zzz': |"),
            ("search-left", "$ |"),
        ],
    ),
    (
        "multiline",
        &[
            ("start", "$ |"),
            ("ps2", "$ for i in 1 2; do\n> |"),
            ("ps2-second", "$ for i in 1 2; do\n> echo \"row $i\"\n> |"),
            ("ran-loop", "> echo \"row $i\"\n> done\nrow 1\nrow 2\n$ |"),
            (
                "recalled-loop",
                "row 2\n$ for i in 1 2; do echo \"row $i\"; done|",
            ),
            (
                "recalled-loop-home",
                "row 2\n$ |for i in 1 2; do echo \"row $i\"; done",
            ),
            (
                "ctrl-c",
                "row 2\n$ ^Cr i in 1 2; do echo \"row $i\"; done\n$ |",
            ),
            ("open-quote", "$ echo 'first line\n> |"),
            ("ctrl-c-quote", "$ echo 'first line\n> ^C\n$ |"),
            (
                "pasted",
                "$ echo one\necho two is a longer line than one\necho three|",
            ),
            (
                "paste-edited",
                "$ echo one\necho two is a longer line than one\necho thre|",
            ),
            (
                "paste-ran",
                "echo thre\none\ntwo is a longer line than one\nthre\n$ |",
            ),
        ],
    ),
    (
        "complete",
        &[
            ("start", "$ |"),
            ("complete-prefix", "$ echo file-0|"),
            ("complete-list", "$ echo file-0|"),
            ("complete-more", "$ echo file-00|"),
            (
                "complete-list-2",
                "$ echo file-00\nfile-001.txt  file-006.txt\nfile-002.txt  file-007.txt\nfile-003.txt  file-008.txt\nfile-004.txt  file-009.txt\nfile-005.txt\n$ echo file-00|",
            ),
            (
                "complete-one",
                "file-001.txt  file-006.txt\nfile-002.txt  file-007.txt\nfile-003.txt  file-008.txt\nfile-004.txt  file-009.txt\nfile-005.txt\n$ echo file-003.txt |",
            ),
            (
                "ctrl-c",
                "file-001.txt  file-006.txt\nfile-002.txt  file-007.txt\nfile-003.txt  file-008.txt\nfile-004.txt  file-009.txt\nfile-005.txt\n$ echo file-003.txt ^C\n$ |",
            ),
            ("clear", "$ |"),
            (
                "clear-in-line",
                "$ |echo alpha bravo charlie delta echo foxtrot golf",
            ),
        ],
    ),
    (
        "resize",
        &[
            ("start", "$ |"),
            ("ran", "$ echo before\nbefore\n$ |"),
            (
                "typed",
                "$ echo before\nbefore\n$ echo alpha bravo charlie delta echo foxtrot golf|",
            ),
            (
                "narrow",
                "$ echo before\nbefore\n$ echo alpha bravo charlie delta echo foxtrot golf|",
            ),
            (
                "narrow-typed",
                "$ echo before\nbefore\n$ echo alpha bravo charlie delta echo foxtrot golf!|",
            ),
            (
                "wide",
                "$ echo before\nbefore\n$ echo alpha bravo charlie delta echo foxtrot golf!|",
            ),
            (
                "wide-typed",
                "$ echo before\nbefore\n$ echo alpha bravo charlie delta echo foxtrot golf!?|",
            ),
            (
                "wide-home",
                "$ echo before\nbefore\n$ |echo alpha bravo charlie delta echo foxtrot golf!?",
            ),
            (
                "narrow-home",
                "$ echo before\nbefore\n$ |echo alpha bravo charlie delta echo foxtrot golf!?",
            ),
            (
                "narrow-home-typed",
                "$ echo before\nbefore\n$ Q|echo alpha bravo charlie delta echo foxtrot golf!?",
            ),
            (
                "taller",
                "$ echo before\nbefore\n$ Q|echo alpha bravo charlie delta echo foxtrot golf!?",
            ),
            (
                "shorter",
                "$ echo before\nbefore\n$ Q|echo alpha bravo charlie delta echo foxtrot golf!?",
            ),
            (
                "shorter-end",
                "$ echo before\nbefore\n$ Qecho alpha bravo charlie delta echo foxtrot golf!?|",
            ),
            (
                "ctrl-c",
                "$ echo before\nbefore\n$ Qecho alpha bravo charlie delta echo foxtrot golf!?^C\n$ |",
            ),
        ],
    ),
    (
        "unicode",
        &[
            ("start", "$ |"),
            ("wide-19", "$ echo 日本語日本語日|"),
            ("wide-wrapped", "$ echo 日本語日本語日本|"),
            ("wide-rubbed", "$ echo 日本語日本語日|"),
            ("wide-home", "$ |echo 日本語日本語日語語"),
            ("wide-shifted", "$ x|echo 日本語日本語日語語"),
            ("wide-unshifted", "$ x|cho 日本語日本語日語語"),
            ("wide-delete", "$ xcho 日本語日本語日|語"),
            ("wide-killed", "$ |語"),
            ("wide-cleared", "$ |"),
            ("mark-typed", "$ echo cafe\u{301} nai\u{308}ve|"),
            ("mark-left", "$ echo cafe\u{301} n|ai\u{308}ve"),
            ("mark-insert", "$ echo cafe\u{301} nX|ai\u{308}ve"),
            ("mark-rubout", "$ echo cafe\u{301} |ai\u{308}ve"),
            ("mark-home", "$ |echo cafe\u{301} ai\u{308}ve"),
            ("ctrl-c", "$ ^Cho cafe\u{301} ai\u{308}ve\n$ |"),
            ("mark-edge-19", "$ echo 12345678901e\u{301}|"),
            // readline sends the wrap between the letter and its mark
            ("mark-edge-20", "$ echo 12345678901e\u{301}u\u{308}|"),
            ("mark-edge-21", "$ echo 12345678901e\u{301}u\u{308}z|"),
        ],
    ),
    (
        "case",
        &[
            ("start", "$ |"),
            ("typed", "$ echo abcde fghijk lmno|"),
            ("before-word", "$ echo abcde| fghijk lmno"),
            ("upper-to-edge", "$ echo abcde FGHIJK| lmno"),
            ("end", "$ echo abcde FGHIJK lmno|"),
            ("ran", "$ echo abcde FGHIJK lmno\nabcde FGHIJK lmno\n$ |"),
            ("at-seam", "$ echo abcde fghijk|lmno"),
            ("transpose-1", "$ echo abcde fghijlk|mno"),
            ("transpose-2", "$ echo abcde fghijlmk|no"),
            ("transpose-3", "$ echo abcde fghijlmnk|o"),
            ("ctrl-c", "$ echo abcde fghijlmnk^C\n$ |"),
        ],
    ),
    (
        "ran-edited",
        &[
            ("start", "$ |"),
            ("typed", "$ echo abcd efgh ijkl mn|"),
            ("word-deleted", "$ echo abcd| ijkl mn"),
            ("ran", "$ echo abcd ijkl mn\nabcd ijkl mn\n$ |"),
            ("full-row", "abcd ijkl mn\n$ echo 1234567890123|"),
            (
                "ran-full-row",
                "abcd ijkl mn\n$ echo 1234567890123\n1234567890123\n$ |",
            ),
        ],
    ),
];

const PSREADLINE: &[(&str, &[(&str, &str)])] = &[
    (
        "edit",
        &[
            (
                "typed",
                "K:ready\nPS> echo alpha bravo charlie delta echo foxtrot golf|",
            ),
            (
                "home",
                "K:ready\nPS> |echo alpha bravo charlie delta echo foxtrot golf",
            ),
            (
                "end",
                "K:ready\nPS> echo alpha bravo charlie delta echo foxtrot golf|",
            ),
            (
                "word-left",
                "K:ready\nPS> echo alpha bravo charlie delta echo foxtrot |golf",
            ),
            (
                "word-left-3",
                "K:ready\nPS> echo alpha bravo charlie delta |echo foxtrot golf",
            ),
            (
                "word-right",
                "K:ready\nPS> echo alpha bravo charlie delta echo |foxtrot golf",
            ),
            (
                "ctrl-backspace",
                "K:ready\nPS> echo alpha bravo charlie delta |foxtrot golf",
            ),
            (
                "ctrl-delete",
                "K:ready\nPS> echo alpha bravo charlie delta | golf",
            ),
            (
                "insert-middle",
                "K:ready\nPS> echo alpha bravo charlie delta XY| golf",
            ),
            (
                "backspace-middle",
                "K:ready\nPS> echo alpha bravo charlie delta| golf",
            ),
            (
                "delete-head",
                "K:ready\nPS> |alpha bravo charlie delta golf",
            ),
            ("reverted", "K:ready\nPS> |"),
        ],
    ),
    (
        "edge",
        &[
            ("edge-19", "K:ready\nPS> echo 1234567890|"),
            ("edge-20", "K:ready\nPS> echo 12345678901¦"),
            ("edge-21", "K:ready\nPS> echo 123456789012|"),
            ("edge-back-20", "K:ready\nPS> echo 12345678901|"),
            ("edge-back-19", "K:ready\nPS> echo 1234567890 ¦"),
            ("edge-home", "K:ready\nPS> |echo 12345678901234567"),
            ("edge-insert-home", "K:ready\nPS> Z|echo 12345678901234567"),
            ("edge-delete-next", "K:ready\nPS> Z|cho 12345678901234567"),
            ("edge-end", "K:ready\nPS> Zcho 12345678901234567|"),
            (
                "edge-ctrl-c",
                "K:ready\nPS> Zcho 12345678901234567^C\nPS> |",
            ),
        ],
    ),
    (
        "history",
        &[
            (
                "ran-long",
                "K:ready\nPS> echo \"one two three four five six seven eight\"\none two three four five six seven eight\nPS> |",
            ),
            (
                "ran-short",
                "one two three four five six seven eight\nPS> echo hi\nhi\nPS> |",
            ),
            ("up-short", "hi\nPS> echo hi|"),
            (
                "up-long",
                "hi\nPS> echo \"one two three four five six seven eight\"|",
            ),
            ("down-short", "hi\nPS> echo hi|"),
            ("ran-recalled", "hi\nPS> echo hi\nhi\nPS> |"),
            // one entry further back than the long line: the recorder's own first command, seven full rows on the last
            // of which conhost makes the next with a CR LF
            (
                "up-long-again",
                "hi\nPS> Set-PSReadLineOption -HistorySaveStyle SaveNothing -HistorySavePath .\\none.txt -BellStyle None; $host.UI.RawUI.WindowTitle = 't'; function prompt { 'PS> ' }; Write-Host K:ready\n|",
            ),
            (
                "down-short-again",
                "hi\nPS> echo \"one two three four five six seven eight\"|",
            ),
            ("down-empty", "hi\nPS> echo hi|"),
            ("search-open", "hi\nPS> echo hi|\nbck-i-search: _"),
            (
                "search-found",
                "hi\nPS> echo \"one two |three four five six seven eight\"\nbck-i-search: thr_",
            ),
            (
                "search-taken",
                "hi\nPS> echo \"one two t|hree four five six seven eight\"",
            ),
            (
                "ctrl-c",
                "hi\nPS> echo \"one two three four five six seven eight\"^C\nPS> |",
            ),
        ],
    ),
    (
        "multiline",
        &[
            ("continued", "K:ready\nPS> foreach ($i in 1,2) {\n>> |"),
            (
                "continued-second",
                "K:ready\nPS> foreach ($i in 1,2) {\n>> \"row $i\"\n>> |",
            ),
            (
                "ran-loop",
                "K:ready\nPS> foreach ($i in 1,2) {\n>> \"row $i\"\n>> }\nrow 1\nrow 2\nPS> |",
            ),
            (
                "recalled-loop",
                "row 2\nPS> foreach ($i in 1,2) {\n>> \"row $i\"\n>> }|",
            ),
            (
                "recalled-loop-home",
                "row 2\nPS> foreach ($i in 1,2) {\n>> \"row $i\"\n>> |}",
            ),
            (
                "ctrl-c",
                "row 2\nPS> foreach ($i in 1,2) {\n>> \"row $i\"\n>> }^C\nPS> |",
            ),
        ],
    ),
    (
        "complete",
        &[
            (
                "menu",
                "K:ready\nPS> echo .\\file-00|1.txt\nfile-001.txt  file-006.txt\nfile-002.txt  file-007.txt\nfile-003.txt  file-008.txt\nfile-004.txt  file-009.txt\nfile-005.txt",
            ),
            (
                "menu-right",
                "K:ready\nPS> echo .\\file-00|6.txt\nfile-001.txt  file-006.txt\nfile-002.txt  file-007.txt\nfile-003.txt  file-008.txt\nfile-004.txt  file-009.txt\nfile-005.txt",
            ),
            ("menu-left", "K:ready\nPS> echo file-00|"),
            ("reverted", "K:ready\nPS> |"),
            (
                "ran-after-menu",
                "K:ready\nPS> echo 1;echo 2;echo 3\n1\n2\n3\nPS> |",
            ),
            ("tab-one", "3\nPS> echo .\\file-001.txt|"),
            ("ctrl-c", "3\nPS> echo .\\file-001.txt^C\nPS> |"),
        ],
    ),
    (
        "resize",
        &[
            ("ran", "K:ready\nPS> echo before\nbefore\nPS> |"),
            (
                "typed",
                "K:ready\nPS> echo before\nbefore\nPS> echo alpha bravo charlie delta echo foxtrot golf|",
            ),
            (
                "narrow",
                "K:ready\nPS> echo before\nbefore\nPS> echo alpha bravo charlie delta echo foxtrot golf|",
            ),
            (
                "narrow-typed",
                "K:ready\nPS> echo before\nbefore\nPS> echo alpha bravo charlie delta echo foxtrot golf!|",
            ),
            (
                "wide",
                "K:ready\nPS> echo before\nbefore\nPS> echo alpha bravo charlie delta echo foxtrot golf!|",
            ),
            (
                "wide-typed",
                "K:ready\nPS> echo before\nbefore\nPS> echo alpha bravo charlie delta echo foxtrot golf!?|",
            ),
            (
                "wide-home",
                "K:ready\nPS> echo before\nbefore\nPS> |echo alpha bravo charlie delta echo foxtrot golf!?",
            ),
            (
                "wide-home-typed",
                "K:ready\nPS> echo before\nbefore\nPS> Q|echo alpha bravo charlie delta echo foxtrot golf!?",
            ),
            (
                "ctrl-c",
                "K:ready\nPS> echo before\nbefore\nPS> Qecho alpha bravo charlie delta echo foxtrot golf!?^C\nPS> |",
            ),
        ],
    ),
    (
        "unicode",
        &[
            // conhost writes a real space in the last column before a wide character that does not fit, the same bytes
            // as for a typed one: it stays in the text
            ("wide-17", "PS> echo 日本語日本 語|"),
            ("wide-19", "PS> echo 日本語日本 語日|"),
            ("wide-wrapped", "PS> echo 日本語日本 語日本|"),
            ("wide-rubbed", "PS> echo 日本語日本 語日|"),
            ("wide-home", "PS> |echo 日本語日本 語日"),
            ("wide-shifted", "PS> x|echo 日本語日本語日"),
            ("ctrl-c", "PS> xecho 日本語日本語日^C\nPS> |"),
            ("mark-typed", "PS> echo cafe\u{301} x|"),
            ("mark-rubout", "PS> echo cafe| x"),
            ("ctrl-c-2", "PS> echo cafe x^C\nPS> |"),
        ],
    ),
    (
        "paste",
        &[
            (
                "pasted",
                "K:ready\nPS> echo one\none\nPS> echo \"two is a longer line than one\"\ntwo is a longer line than one\nPS> echo three|",
            ),
            (
                "paste-ran",
                "two is a longer line than one\nPS> echo three\nthree\nPS> |",
            ),
        ],
    ),
];

#[test]
fn bash_readline_captures_leave_the_line_the_keys_made() {
    for bytewise in [false, true] {
        replay(include_str!("shell/bash.jsonl"), bytewise, BASH);
    }
}

#[test]
fn psreadline_captures_leave_the_line_the_keys_made() {
    for bytewise in [false, true] {
        replay(include_str!("shell/psreadline.jsonl"), bytewise, PSREADLINE);
    }
}

/// Written from the documented meaning of the sequences, not captured: ECH up to the last column, EL 1 at it and DCH
/// each leave it blank, so the row ends there (xterm's rule for EL 0). Short of the last column the line still wraps.
#[test]
fn erasing_the_last_column_ends_the_soft_wrap() {
    for kind in [TabKind::Program, TabKind::ConptyInbox] {
        for (edit, joined) in [
            ("\x1b[1;5H\x1b[X", true),
            ("\x1b[1;5H\x1b[5X", true),
            ("\x1b[1;5H\x1b[6X", false),
            ("\x1b[1;5H\x1b[99X", false),
            ("\x1b[1;10H\x1b[1K", false),
            ("\x1b[1;5H\x1b[P", false),
        ] {
            let mut t = terminal(kind, 10, 4);
            t.advance(b"0123456789next");
            assert!(t.row(0).wrapped());
            t.advance(edit.as_bytes());
            assert_eq!(t.row(0).wrapped(), joined, "{kind:?} {edit:?}");
        }
    }
}

/// A line that fills its row, Home, End, one more letter: the bytes of readline's `edge-20`, `edge-home` and `end`
/// checkpoints put together. The LF of the End key is a move, and the line stays one.
#[test]
fn moving_down_inside_a_full_line_keeps_the_soft_wrap() {
    let mut t = terminal(TabKind::Program, 20, 4);
    for (bytes, want) in [
        ("$ echo 1234567890123 \r", "$ echo 1234567890123|"),
        ("\x1b[A\x1b[C\x1b[C", "$ |echo 1234567890123"),
        ("\r\n\r", "$ echo 1234567890123|"),
        ("4", "$ echo 12345678901234|"),
        // and with a wide character in the last two columns
        (
            "\x1b[H\x1b[2J$ echo 12345678901語 \r",
            "$ echo 12345678901語|",
        ),
        ("\x1b[A\x1b[C\x1b[C", "$ |echo 12345678901語"),
        ("\r\n\r", "$ echo 12345678901語|"),
        ("4", "$ echo 12345678901語4|"),
    ] {
        t.advance(bytes.as_bytes());
        compare(&mut t, TabKind::Program, want).unwrap();
    }
}

/// The editor rewrites the final cell after returning from Home, then submits the line.
#[test]
fn a_hard_break_after_rewriting_the_edge_drops_the_empty_continuation() {
    for newline in ["\r\n", "\n\r"] {
        let mut t = terminal(TabKind::Program, 6, 4);
        t.advance(b"abcdef \r\x1b[A\x1b[6Gf");
        assert!(t.row(0).wrapped());
        t.advance(newline.as_bytes());
        t.advance(b"output");
        assert!(!t.row(0).wrapped());
        assert_eq!(copied(&mut t), "abcdef\noutput");
        assert!(t.find_all("foutput").is_empty());
        assert!(t.accessible(0).text.starts_with("abcdef\noutput"));
    }
}

/// A line one character past its row, Backspace, one more letter: the bytes of readline's `edge-20`, `edge-21` and
/// `edge-back-20` checkpoints. It stays one line.
#[test]
fn typing_again_after_backspace_over_the_edge_keeps_the_line_whole() {
    let mut t = terminal(TabKind::Program, 20, 4);
    for (bytes, want) in [
        ("$ echo 1234567890123 \r4", "$ echo 12345678901234|"),
        ("\r\x1b[K", "$ echo 1234567890123|"),
        ("5", "$ echo 12345678901235|"),
    ] {
        t.advance(bytes.as_bytes());
        compare(&mut t, TabKind::Program, want).unwrap();
    }
}

#[test]
fn erasing_a_whole_continuation_detaches_it_before_the_next_write() {
    let mut t = terminal(TabKind::Program, 6, 4);
    t.advance(b"abcdefnext\x1b[2;1H\x1b[2K");
    assert!(!t.row(0).wrapped());
    t.advance(b"new");
    assert_eq!(copied(&mut t), "abcdef\nnew");
}

/// A saved cursor can still have pending wrap after an erase removed the cell under it. The erased edge is a
/// gap before the wide glyph. A space actually printed at the edge has the same bytes as conhost's literal pad,
/// and must survive. Check logical text on screen, in scrollback and after reflow.
#[test]
fn wide_wrap_omits_only_the_provable_gap() {
    for graphemes in ["", "\x1b[?2027h"] {
        for (edit, space) in [("", " "), ("\x1b7\x1b[X\x1b8", ""), ("\x1b[31m", " ")] {
            let mut t = terminal(TabKind::ConptyInbox, 4, 4);
            let text = format!("abc{space}\u{754c}");
            let bytes =
                format!("{graphemes}abc {edit}\x1b]8;;https://example.org\x07\u{754c}\x1b]8;;\x07");
            for b in bytes.bytes() {
                t.advance(&[b]);
            }
            assert!(t.row(0).wrapped());
            assert_eq!(copied(&mut t), text);
            assert_eq!(t.find_all(&text).len(), 1);
            assert!(t.accessible(0).text.starts_with(&text));
            let wide = Point { line: 1, col: 0 };
            assert_eq!(t.link_at_point(wide), Some("https://example.org"));
            t.select_start(wide, SelKind::Words);
            assert_eq!(
                t.selection_text().unwrap(),
                if space.is_empty() { &text } else { "\u{754c}" }
            );
            t.select_start(wide, SelKind::Lines);
            assert_eq!(t.selection_text().unwrap(), text);
            t.advance(b"\r\n\r\n\r\n\r\n");
            assert!(copied(&mut t).starts_with(&text));
            assert_eq!(t.find_all(&text).len(), 1);
            t.resize(12, 4);
            assert_eq!(t.find_all(&text).len(), 1);
        }
    }
}

/// A mark and a wide letter at the edge of a screen ten columns wide (twelve for PSReadLine), typed and taken back. The
/// bytes are what bash 5.2 (readline 8.2), zsh 5.9 with `combining_chars` and PSReadLine 2.0 behind Windows' ConPTY
/// sent for these keys. readline ends a full row itself, with a space and CR, before it sends a mark that belongs to
/// the row's last letter. The space that zsh and conhost put in a last column too narrow for a wide letter looks like
/// any other space, so it stays in the line.
#[test]
fn marks_and_wide_letters_at_the_edge_leave_a_clean_line() {
    use TabKind::{ConptyInbox, Program};
    const NINE: &str = "\x1b[C\x1b[C\x1b[C\x1b[C\x1b[C\x1b[C\x1b[C\x1b[C\x1b[C";
    let up = format!("\x1b[A{NINE}");
    let taken_back = format!("{up}y \r\x1b[K{up}");
    /// Its name, its tab, the screen's columns, and each step's bytes with the line they leave.
    type Session<'a> = (&'a str, TabKind, usize, &'a [(&'a str, &'a str)]);
    let sessions: &[Session] = &[
        (
            "bash types a mark",
            Program,
            10,
            &[
                ("$ pppppppe \r\u{301}y", "$ pppppppe\u{301}y|"),
                ("\r", "$ pppppppe\u{301}|y"),
                (&up, "$ ppppppp|e\u{301}y"),
                ("\r\n\r", "$ pppppppe\u{301}|y"),
                (&taken_back, "$ ppppppp|y"),
            ],
        ),
        (
            "bash inserts a mark",
            Program,
            10,
            &[
                ("$ pppppppy \r", "$ pppppppy|"),
                (&up, "$ ppppppp|y"),
                ("ey\r", "$ pppppppe|y"),
                ("\u{301}y\r", "$ pppppppe\u{301}|y"),
                ("\u{323}y\r", "$ pppppppe\u{301}\u{323}|y"),
            ],
        ),
        (
            "bash marks a wide letter",
            Program,
            10,
            &[
                (
                    "$ pppppp\u{4fee} \r\u{301}\u{323}y",
                    "$ pppppp\u{4fee}\u{301}\u{323}y|",
                ),
                ("\r", "$ pppppp\u{4fee}\u{301}\u{323}|y"),
            ],
        ),
        (
            "bash wraps a wide letter",
            Program,
            10,
            &[
                (
                    "$ ppppppp \x1b[K\u{4fee}\u{7406}y",
                    "$ ppppppp\u{4fee}\u{7406}y|",
                ),
                ("\x08\x08\x08\r", "$ ppppppp|\u{4fee}\u{7406}y"),
                ("\x1b[2P\u{7406}y\r", "$ ppppppp|\u{7406}y"),
                (&taken_back, "$ ppppppp|y"),
            ],
        ),
        (
            "zsh types a mark",
            Program,
            10,
            &[
                (
                    "$ pppppppe \r\x1b[K\x1b[A\x1b[9Ce\u{301} \x1b[K\ry",
                    "$ pppppppe\u{301}y|",
                ),
                ("\r\x1b[A\x1b[9C", "$ ppppppp|e\u{301}y"),
            ],
        ),
        (
            "zsh wraps a wide letter",
            Program,
            10,
            &[
                (
                    "$ ppppppp\x1b[7m \x1b[27m\u{4fee}\x1b[K\u{7406}y",
                    "$ ppppppp \u{4fee}\u{7406}y|",
                ),
                ("\x08\x08\x08y  \x08\x08\x08", "$ ppppppp \u{4fee}|y"),
                ("\x1b[A\x1b[7C\x1b[27my  \x1b[K\x1b[A\x1b[7C", "$ ppppppp|y"),
            ],
        ),
        (
            "PSReadLine types a mark",
            ConptyInbox,
            12,
            &[
                (
                    "PS> \x1b[?25l\x1b[93mpppppppe\u{301}y\x1b[?25h",
                    "PS> pppppppe\u{301}y|",
                ),
                ("\x1b[m\x08", "PS> pppppppe\u{301}|y"),
                ("\r", "PS> pppppppe|\u{301}y"),
                ("\x1b[1C", "PS> pppppppe\u{301}|y"),
                (
                    "\x1b[?25l\x1b[93m\x1b[1;5Hpppppppey \r\x1b[?25h",
                    "PS> pppppppe|y",
                ),
            ],
        ),
        (
            "PSReadLine wraps a wide letter",
            ConptyInbox,
            12,
            &[
                (
                    "PS> \x1b[93mppppppp \u{4fee}\u{7406}y",
                    "PS> ppppppp \u{4fee}\u{7406}y|",
                ),
                ("\x1b[m\x08\x1b[2;3H", "PS> ppppppp \u{4fee}|\u{7406}y"),
            ],
        ),
    ];
    for &(session, kind, cols, steps) in sessions {
        for bytewise in [false, true] {
            let mut t = terminal(kind, cols, 5);
            for (n, (bytes, want)) in steps.iter().enumerate() {
                if bytewise {
                    bytes.bytes().for_each(|b| t.advance(&[b]));
                } else {
                    t.advance(bytes.as_bytes());
                }
                if let Err(e) = compare(&mut t, kind, want) {
                    panic!("{session}, step {n}: {e}");
                }
            }
        }
    }
}

/// Frame 19 of bash's resize session clears the old cursor row first, then goes up once and clears again.
/// Repeat that protocol with different widths, including two resizes before the editor sees either signal.
#[test]
fn relative_resize_redraw_clears_only_the_old_editor_rows() {
    for history in ["", "log0\r\nlog1\r\nlog2\r\nlog3\r\nlog4\r\nlog5\r\n"] {
        for prompt in ["$ ", "directory\r\n$ ", "directory\r\nbranch\r\n$ "] {
            let last_prompt = "$ ";
            let command = "echo abcdefghijklmnop";
            let mut t = terminal(TabKind::Program, 12, 7);
            t.advance(format!("{history}\x1b[?2004h{prompt}{command}").as_bytes());
            let wanted = format!("{history}{prompt}{command}").replace("\r", "");
            let mut original_width = 12;
            for widths in [&[60][..], &[17, 9][..], &[45, 55][..], &[14][..]] {
                let up = (last_prompt.len() + command.len() - 1) / original_width;
                for &width in widths {
                    t.resize(width, 7);
                }
                let mut redraw = "\r\x1b[K\r".to_string();
                for _ in 0..up {
                    redraw.push_str("\x1b[A\x1b[K\r");
                }
                redraw.push_str(last_prompt);
                redraw.push_str(command);
                t.advance(redraw.as_bytes());
                assert_eq!(copied(&mut t), wanted, "{history:?} {prompt:?} {widths:?}");
                original_width = *widths.last().unwrap();
            }
        }
    }
}

#[test]
fn streamed_output_keeps_its_logical_cursor_across_resizes() {
    let mut t = terminal(TabKind::Program, 8, 6);
    t.advance(b"prior\r\n");
    let line = "0123456789".repeat(100);
    for (part, width) in line
        .as_bytes()
        .chunks(43)
        .zip([12, 19, 6, 35].into_iter().cycle())
    {
        for piece in part.chunks(5) {
            t.advance(piece);
        }
        t.resize(width, 6);
    }
    assert_eq!(copied(&mut t), format!("prior\n{line}"));

    let mut t = terminal(TabKind::Program, 8, 6);
    t.advance(b"\x1b[?2004h0123456789");
    t.resize(16, 6);
    t.advance(b"ab");
    assert_eq!(copied(&mut t), "0123456789ab");

    // shorter as well, before anything is written: the top row goes and the place moves with its line
    let mut t = terminal(TabKind::Program, 8, 6);
    t.advance(b"a\r\nb\r\nc\r\n\x1b[?2004h0123456789");
    t.resize(16, 6);
    t.resize(16, 4);
    t.advance(b"ab");
    assert_eq!(copied(&mut t), "a\nb\nc\n0123456789ab");
}

#[test]
fn alternate_screen_pager_keeps_physical_rows_during_resize() {
    let mut t = terminal(TabKind::Program, 8, 5);
    t.advance(b"primary\r\n\x1b[?1049h\x1b[H\x1b[?2004h0123456789\x1b[4;1H:");
    t.resize(16, 5);
    assert_eq!((t.cursor().row, t.cursor().col), (3, 1));
    assert_eq!(t.row_cells(1)[0].char(), Some('8'));
    t.resize(4, 5);
    assert_eq!((t.cursor().row, t.cursor().col), (3, 1));
    assert_eq!(copied(&mut t), "012389\n\n:");
    t.advance(b"\x1b[?1049l");
    assert_eq!(copied(&mut t), "primary");
}

/// The zeta binding bridge leaves redraw to its editor (docs/CAPABILITIES.md, OSC 20463). The redraw is made up for
/// this test. The fish fixture models the documented colored left prompt and single-line right prompt, with OSC 133
/// around the prompt. Both redraw with positioning commands.
#[test]
fn positioned_prompt_redraws_keep_their_text_separate() {
    for (prompt, right) in [
        ("\x1b[32mzeta> \x1b[m", ""),
        ("\x1b]133;A\x07\x1b[35mfish> \x1b[m\x1b]133;B\x07", "time"),
    ] {
        let mut t = terminal(TabKind::Program, 10, 5);
        t.advance(format!("old\r\n\x1b[?2004h{prompt}abcdef").as_bytes());
        for width in [30, 24, 36] {
            t.resize(width, 5);
            t.advance(format!("\x1b[2;1H\x1b[J{prompt}abcdef").as_bytes());
            if !right.is_empty() {
                t.advance(
                    format!("\x1b[2;{}H{right}\x1b[2;13H", width - right.len() + 1).as_bytes(),
                );
            }
            let name = if right.is_empty() { "zeta" } else { "fish" };
            assert_eq!(
                copied(&mut t),
                format!(
                    "old\n{name}> abcdef{}{right}",
                    " ".repeat(if right.is_empty() {
                        0
                    } else {
                        width - 12 - right.len()
                    })
                )
            );
            assert!(!t.row(0).wrapped());
            assert!(!t.row(1).wrapped());
        }
    }
}

#[test]
fn detected_links_follow_the_same_wrap_and_gap_as_copy() {
    let prefix = "https://example.org/";
    let url = format!("{prefix}\u{754c}");
    for (at_edge, wrapped) in [("", true), (" ", true), ("\r\n", false)] {
        let mut t = terminal(TabKind::ConptyInbox, prefix.len() + 1, 3);
        t.advance(format!("{prefix}{at_edge}\u{754c}").as_bytes());
        let from = Point { line: 0, col: 0 };
        let to = Point { line: 1, col: 0 };
        let joins = at_edge.is_empty();
        assert_eq!(t.row(0).wrapped(), wrapped);
        assert_eq!(
            t.detected_url_at_point(from).as_deref(),
            Some(if joins { &url } else { prefix })
        );
        assert_eq!(
            t.detected_url_at_point(to).as_deref(),
            joins.then_some(url.as_str())
        );
    }
}

fn terminal(kind: TabKind, cols: usize, rows: usize) -> Term {
    let mut t = Term::new(Config {
        cols,
        rows,
        kind,
        ..Default::default()
    });
    t.keyboard_owner(true);
    t
}

/// Not captured (PSReadLine 2.0.0 has no predictions): written from the documentation of PSReadLine's inline view.
/// The rest of a history line is drawn behind the cursor in `InlinePredictionColor` (`CSI 97;2;3 m`), the cursor put
/// back with CUP, and what no longer fits is covered with spaces, over the edge too. pwsh on Linux writes this to
/// the pty itself; the ConPTY tab gets the same from conhost.
#[test]
fn a_prediction_over_the_edge_leaves_nothing_behind() {
    let bytes = concat!(
        "PS> \x1b[?25l\x1b[1;5H\x1b[93mg\x1b[97;2;3mit commit --amend\x1b[0m\x1b[1;6H\x1b[?25h",
        "|\x1b[?25l\x1b[1;5H\x1b[93mgi\x1b[97;2;3mt commit --amend\x1b[0m\x1b[1;7H\x1b[?25h",
        "|\x1b[?25l\x1b[1;5H\x1b[93mgi\x1b[0m                    \x1b[1;7H\x1b[?25h",
        "|\r\nout\r\nPS> ",
    );
    let want = [
        "PS> g|it commit --amend",
        "PS> gi|t commit --amend",
        "PS> gi|",
        "PS> gi\nout\nPS> |",
    ];
    for kind in [TabKind::Program, TabKind::ConptyInbox] {
        for bytewise in [false, true] {
            let mut t = terminal(kind, 16, 6);
            for (step, want) in bytes.split('|').zip(want) {
                if bytewise {
                    step.bytes().for_each(|b| t.advance(&[b]));
                } else {
                    t.advance(step.as_bytes());
                }
                compare(&mut t, kind, want).unwrap();
            }
            // the prediction's faint italics went with it
            assert!(
                t.row_cells(0)
                    .iter()
                    .all(|c| c.flags & (flags::FAINT | flags::ITALIC) == 0)
            );
        }
    }
}

/// The `i` frames of a session.
fn typed(recording: &str, session: &str) -> Vec<Vec<u8>> {
    let mut input = recording.as_bytes();
    let mut here = false;
    let mut out = Vec::new();
    while let Some(Frame { kind, data }) = read_frame(&mut input).unwrap() {
        match (kind.as_str(), str::from_utf8(&data)) {
            ("n", Ok(note)) if note.starts_with("session ") => {
                here = note == format!("session {session}");
            }
            ("i", _) if here => out.push(data),
            _ => {}
        }
    }
    out
}

/// Paste sends what the recordings were made with: bracketed with its line feeds for readline, and a CR a line for
/// PSReadLine, which never asks for mode 2004 in Windows PowerShell 5.1.
#[test]
fn a_pasted_block_is_sent_as_the_recorded_shells_took_it() {
    let mut bash = terminal(TabKind::Program, 30, 8);
    bash.advance(b"\x1b[?2004h$ ");
    let text = "echo one\necho two is a longer line than one\necho three";
    let sent = encode_paste(text, &bash.input_modes()).unwrap();
    assert!(typed(include_str!("shell/bash.jsonl"), "multiline").contains(&sent));
    assert!(!paste_asks(text, &bash.input_modes(), false));

    let conpty = terminal(TabKind::ConptyInbox, 30, 8);
    let text = "echo one\r\necho \"two is a longer line than one\"\r\necho three";
    let sent = encode_paste(text, &conpty.input_modes()).unwrap();
    assert!(typed(include_str!("shell/psreadline.jsonl"), "paste").contains(&sent));
    assert!(paste_asks(text, &conpty.input_modes(), false));
}

/// The editing keys: xterm's bytes with DECCKM off and on (terminfo's `kLFT5` family is never SS3), and conhost's
/// key records `CSI vk ; scan ; char ; down ; state ; repeat _` once it set mode 9001.
#[test]
fn editing_keys_send_what_the_line_editors_read() {
    let none = Mods::NONE;
    let ctrl = Mods { ctrl: true, ..none };
    let alt = Mods { alt: true, ..none };
    let shift = Mods {
        shift: true,
        ..none
    };
    let recorded = [
        typed(include_str!("shell/bash.jsonl"), "edit"),
        typed(include_str!("shell/bash.jsonl"), "history"),
        typed(include_str!("shell/bash.jsonl"), "ran-edited"),
    ]
    .concat()
    .concat();
    for (code, logical, scan, mods, normal, app, record, in_recording) in [
        (
            "Home",
            "Home",
            0xe047,
            none,
            "\x1b[H",
            "\x1bOH",
            "36;71;0;1;256;1",
            true,
        ),
        (
            "End",
            "End",
            0xe04f,
            none,
            "\x1b[F",
            "\x1bOF",
            "35;79;0;1;256;1",
            true,
        ),
        (
            "ArrowUp",
            "ArrowUp",
            0xe048,
            none,
            "\x1b[A",
            "\x1bOA",
            "38;72;0;1;256;1",
            true,
        ),
        (
            "ArrowDown",
            "ArrowDown",
            0xe050,
            none,
            "\x1b[B",
            "\x1bOB",
            "40;80;0;1;256;1",
            true,
        ),
        (
            "ArrowLeft",
            "ArrowLeft",
            0xe04b,
            ctrl,
            "\x1b[1;5D",
            "\x1b[1;5D",
            "37;75;0;1;264;1",
            true,
        ),
        (
            "ArrowRight",
            "ArrowRight",
            0xe04d,
            ctrl,
            "\x1b[1;5C",
            "\x1b[1;5C",
            "39;77;0;1;264;1",
            true,
        ),
        (
            "ArrowLeft",
            "ArrowLeft",
            0xe04b,
            shift,
            "\x1b[1;2D",
            "\x1b[1;2D",
            "37;75;0;1;272;1",
            false,
        ),
        (
            "Delete",
            "Delete",
            0xe053,
            none,
            "\x1b[3~",
            "\x1b[3~",
            "46;83;0;1;256;1",
            true,
        ),
        (
            "Delete",
            "Delete",
            0xe053,
            ctrl,
            "\x1b[3;5~",
            "\x1b[3;5~",
            "46;83;0;1;264;1",
            false,
        ),
        (
            "Backspace",
            "Backspace",
            14,
            none,
            "\x7f",
            "\x7f",
            "8;14;8;1;0;1",
            true,
        ),
        (
            "Backspace",
            "Backspace",
            14,
            ctrl,
            "\x08",
            "\x08",
            "8;14;127;1;8;1",
            false,
        ),
        (
            "KeyW",
            "w",
            17,
            ctrl,
            "\x17",
            "\x17",
            "87;17;23;1;8;1",
            true,
        ),
        (
            "KeyD",
            "d",
            32,
            alt,
            "\x1bd",
            "\x1bd",
            "68;32;100;1;2;1",
            true,
        ),
        (
            "KeyR",
            "r",
            19,
            ctrl,
            "\x12",
            "\x12",
            "82;19;18;1;8;1",
            true,
        ),
        ("KeyC", "c", 46, ctrl, "\x03", "\x03", "67;46;3;1;8;1", true),
        (
            "Tab",
            "Tab",
            15,
            shift,
            "\x1b[Z",
            "\x1b[Z",
            "9;15;9;1;16;1",
            false,
        ),
    ] {
        let key = RawKey {
            code,
            logical,
            scan: Some(scan),
            mods,
            pressed: true,
            ..Default::default()
        };
        let mut unix = terminal(TabKind::Program, 80, 24);
        assert_eq!(unix.pty_key(0, &key), normal.as_bytes(), "{code} {mods:?}");
        unix.advance(b"\x1b[?1h");
        assert_eq!(
            unix.pty_key(1, &key),
            app.as_bytes(),
            "{code} {mods:?} DECCKM"
        );
        let mut con = terminal(TabKind::ConptyInbox, 80, 24);
        con.advance(b"\x1b[?1h\x1b[?9001h");
        let sent = String::from_utf8(con.pty_key(0, &key)).unwrap();
        assert_eq!(sent, format!("\x1b[{record}_"), "{code} {mods:?} 9001");
        if in_recording {
            let bytes = normal.as_bytes();
            assert!(recorded.windows(bytes.len()).any(|w| w == bytes), "{code}");
        }
    }
}
