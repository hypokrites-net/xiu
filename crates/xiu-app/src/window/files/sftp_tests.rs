//! A made-up `sftp` answers over two pipes of this process. No program is started.
use super::super::fake::Tree;
use super::*;
use std::io::{PipeReader, PipeWriter, pipe};

fn attrs(entry: &Entry) -> Vec<u8> {
    let mode = match entry.kind {
        Kind::Folder => 0o040_755,
        Kind::File => 0o100_644,
        Kind::Link => 0o120_777,
        Kind::Other => 0o020_600,
    };
    let mut out = 0x8000_000fu32.to_be_bytes().to_vec();
    out.extend(entry.size.unwrap_or(4096).to_be_bytes());
    out.extend([0; 8]);
    out.extend(u32::to_be_bytes(mode));
    out.extend([0; 4]);
    out.extend((entry.time.unwrap_or(0) as u32).to_be_bytes());
    out.extend(1u32.to_be_bytes());
    string(&mut out, b"more@example.test");
    string(&mut out, b"value");
    out
}

fn status(code: u32, words: &str) -> (u8, Vec<u8>) {
    let mut out = code.to_be_bytes().to_vec();
    string(&mut out, words.as_bytes());
    string(&mut out, b"en");
    (STATUS, out)
}

fn result<T>(done: Done<T>) -> (u8, Vec<u8>) {
    match done.map_err(|fault| fault.why) {
        Ok(_) => status(0, "ok"),
        Err(Why::NotFound) => status(2, "No such file"),
        Err(Why::Denied) => status(3, "Permission denied"),
        Err(_) => status(4, "Fail\x1b[31mure"),
    }
}

fn text(out: &mut Vec<u8>, bytes: &[u8]) {
    string(out, bytes);
}

fn serve(mut tree: Tree, mut from: PipeReader, mut to: PipeWriter) {
    let mut lists: Vec<Vec<Entry>> = Vec::new();
    // Two answers change their order, as a server may do it.
    let mut kept: Option<Vec<u8>> = None;
    loop {
        let mut head = [0; 5];
        if from.read_exact(&mut head).is_err() {
            return;
        }
        let length = u32::from_be_bytes(head[..4].try_into().unwrap()) as usize - 1;
        let mut body = vec![0; length];
        from.read_exact(&mut body).unwrap();
        let mut parts = Parts(&body);
        let id = parts.number().unwrap();
        if head[4] == INIT {
            let mut out = 3u32.to_be_bytes().to_vec();
            text(&mut out, STATVFS);
            text(&mut out, b"2");
            send(&mut to, VERSION, &out);
            continue;
        }
        let first = parts.string().unwrap().to_vec();
        let (kind, out) = match head[4] {
            REALPATH => {
                let mut out = 1u32.to_be_bytes().to_vec();
                text(&mut out, b"/home/ada");
                text(&mut out, b"");
                out.extend([0; 4]);
                (NAME, out)
            }
            OPENDIR => {
                let mut all = Vec::new();
                match tree.list(&first, &mut |batch| {
                    all.extend(batch);
                    true
                }) {
                    Err(fault) => result::<()>(Err(fault)),
                    Ok(()) => {
                        lists.push(all);
                        let mut out = Vec::new();
                        text(&mut out, format!("list{}", lists.len() - 1).as_bytes());
                        (HANDLE, out)
                    }
                }
            }
            READDIR => {
                let at: usize = String::from_utf8_lossy(&first)[4..].parse().unwrap();
                let some: Vec<_> = {
                    let all = &mut lists[at];
                    let n = all.len().min(2);
                    all.drain(..n).collect()
                };
                if some.is_empty() {
                    status(1, "end")
                } else {
                    let mut out = (some.len() as u32).to_be_bytes().to_vec();
                    for entry in &some {
                        text(&mut out, &entry.name);
                        text(&mut out, b"-rw-r--r-- as ls has it");
                        out.extend(attrs(entry));
                    }
                    (NAME, out)
                }
            }
            LSTAT => match tree.facts(&first) {
                Ok(entry) => (ATTRS, attrs(&entry)),
                Err(fault) => result::<()>(Err(fault)),
            },
            OPEN => {
                let how = parts.number().unwrap();
                let made = match how & 8 {
                    0 => tree.facts(&first).map(drop),
                    _ => {
                        // Only who asks for a new file keeps the old one.
                        if how & 0x20 == 0 {
                            tree.get().nodes.remove(&first);
                        }
                        tree.make_file(&first)
                    }
                };
                match made {
                    Ok(()) => {
                        let mut out = Vec::new();
                        text(&mut out, &first);
                        (HANDLE, out)
                    }
                    Err(fault) => result::<()>(Err(fault)),
                }
            }
            READ => {
                let at = parts.long().unwrap();
                let most = parts.number().unwrap() as usize;
                let bytes = tree.read(&first, at, most).unwrap();
                match bytes.is_empty() {
                    true => status(1, "end"),
                    false => {
                        let mut out = Vec::new();
                        text(&mut out, &bytes);
                        (DATA, out)
                    }
                }
            }
            WRITE => {
                let at = parts.long().unwrap();
                result(tree.write(&first, at, parts.string().unwrap()))
            }
            CLOSE => status(0, ""),
            MKDIR => result(tree.make_folder(&first)),
            REMOVE => result(tree.delete(&first, false)),
            RMDIR => result(tree.delete(&first, true)),
            // A server that would write over what is there.
            RENAME => {
                let target = parts.string().unwrap();
                tree.get().nodes.remove(target);
                result(tree.rename(&first, target))
            }
            EXTENDED => {
                let mut out = Vec::new();
                for n in [1u64, 4096, 10, 5, 3, 0, 0, 0, 0, 0, 255] {
                    out.extend(n.to_be_bytes());
                }
                (EXTENDED_REPLY, out)
            }
            other => panic!("{other}"),
        };
        let mut whole = ((out.len() + 5) as u32).to_be_bytes().to_vec();
        whole.push(kind);
        whole.extend(id.to_be_bytes());
        whole.extend(out);
        if head[4] == READ && kept.is_none() && id % 2 == 0 && kind == DATA && whole.len() > BLOCK {
            kept = Some(whole);
            continue;
        }
        if to.write_all(&whole).is_err() {
            return;
        }
        if let Some(kept) = kept.take() {
            to.write_all(&kept).unwrap();
        }
    }
}

fn send(to: &mut PipeWriter, kind: u8, body: &[u8]) {
    let mut whole = ((body.len() + 1) as u32).to_be_bytes().to_vec();
    whole.push(kind);
    whole.extend(body);
    to.write_all(&whole).unwrap();
}

/// The two ends that a program would have.
pub(crate) fn pipes(tree: &Tree) -> (Box<dyn Read + Send>, Box<dyn Write + Send>) {
    let ((from, answers), (questions, to)) = (pipe().unwrap(), pipe().unwrap());
    let tree = tree.clone();
    std::thread::spawn(move || serve(tree, questions, answers));
    (Box::new(from), Box::new(to))
}

fn open(tree: &Tree) -> Sftp {
    let (from, to) = pipes(tree);
    Sftp::open(from, to).unwrap()
}

/// A server that has said all this before anybody asks.
fn says(packets: &[(u8, Vec<u8>)]) -> Done<Sftp> {
    let (from, mut answers) = pipe().unwrap();
    let packets = packets.to_vec();
    // Beside the reader: a pipe holds only so much. Who has read enough goes.
    std::thread::spawn(move || {
        let version = (VERSION, 3u32.to_be_bytes().to_vec());
        for (kind, body) in std::iter::once(version).chain(packets) {
            let head = ((body.len() + 1) as u32).to_be_bytes();
            let whole = [&head[..], &[kind], &body].concat();
            if answers.write_all(&whole).is_err() {
                break;
            }
        }
    });
    Sftp::open(Box::new(from), Box::new(std::io::sink()))
}

#[test]
fn a_folder_elsewhere_is_listed_read_and_written() {
    let tree = Tree::new(&["/home/", "/home/a", "/home/b/", "/home/l -> ", "/home/.x"]);
    let mut sftp = open(&tree);
    assert_eq!(sftp.first().unwrap(), b"/home/ada");
    let mut all = Vec::new();
    sftp.list(b"/home", &mut |batch| {
        all.extend(batch);
        true
    })
    .unwrap();
    let kinds: Vec<_> = all
        .iter()
        .map(|e| (e.name.as_slice(), e.kind, e.hidden))
        .collect();
    assert_eq!(
        kinds,
        [
            (&b".x"[..], Kind::File, true),
            (b"a", Kind::File, false),
            (b"b", Kind::Folder, false),
            (b"l", Kind::Link, false)
        ]
    );
    assert_eq!(
        (all[1].size, all[2].size, all[1].rights),
        (Some(7), None, Some(0o644))
    );
    assert_eq!(sftp.room(b"/home"), Some(3 * 4096));

    let big: Vec<u8> = (0..PIECE + 100).map(|n| (n % 249) as u8).collect();
    sftp.make_file(b"/home/big").unwrap();
    sftp.write(b"/home/big", 0, &big[..PIECE]).unwrap();
    sftp.write(b"/home/big", PIECE as u64, &big[PIECE..])
        .unwrap();
    sftp.close().unwrap();
    assert_eq!(tree.file("/home/big").unwrap(), big);
    let mut read = sftp.read(b"/home/big", 0, PIECE).unwrap();
    assert_eq!(read.len(), PIECE);
    read.extend(sftp.read(b"/home/big", PIECE as u64, PIECE).unwrap());
    assert_eq!(read, big);
    assert_eq!(
        sftp.read(b"/home/big", big.len() as u64, PIECE).unwrap(),
        b""
    );

    sftp.make_folder(b"/home/n").unwrap();
    sftp.rename(b"/home/a", b"/home/n/a").unwrap();
    sftp.delete(b"/home/n/a", false).unwrap();
    sftp.delete(b"/home/n", true).unwrap();
    assert_eq!(sftp.facts(b"/home/a").unwrap_err().why, Why::NotFound);
}

#[test]
fn nothing_is_renamed_onto_what_is_there_even_where_the_server_would() {
    let tree = Tree::new(&["/a", "/b"]);
    let mut sftp = open(&tree);
    assert_eq!(sftp.rename(b"/a", b"/b").unwrap_err().why, Why::Exists);
    assert_eq!(sftp.make_file(b"/b").unwrap_err().why, Why::Exists);
    assert_eq!(sftp.make_folder(b"/b").unwrap_err().why, Why::Exists);
    assert_eq!(tree.file("/b").unwrap(), b"/b");
    let fault = sftp.delete(b"/a", true).unwrap_err();
    assert_eq!(
        fault.words,
        "The server could not do it: Fail[U+001B][31mure"
    );
}

#[test]
fn an_answer_that_does_not_fit_ends_the_connection_and_takes_no_memory() {
    let answer = |id: u32, rest: &[u8]| [&id.to_be_bytes()[..], rest].concat();
    let huge = u32::MAX.to_be_bytes();
    for packet in [
        // For a question that nobody asked, a name longer than the packet, and more names than are there.
        (ATTRS, answer(9, &[0; 4])),
        (ATTRS, vec![1]),
        (HANDLE, answer(1, &huge)),
        (DATA, answer(1, &huge)),
        (NAME, answer(1, &huge)),
    ] {
        let mut sftp = says(&[packet]).unwrap();
        let fault = sftp.list(b"/", &mut |_| true).unwrap_err();
        assert_eq!(fault.why, Why::Lost);
    }
    let (from, mut to) = pipe().unwrap();
    to.write_all(&[0xff, 0xff, 0xff, 0xff, VERSION]).unwrap();
    assert!(Sftp::open(Box::new(from), Box::new(std::io::sink())).is_err());
    let (from, mut to) = pipe().unwrap();
    to.write_all(b"Welcome to this server\n").unwrap();
    assert!(Sftp::open(Box::new(from), Box::new(std::io::sink())).is_err());
}

#[test]
fn a_list_without_an_end_and_a_name_without_one_are_not_taken() {
    let reply = |id: u32, rest: &[u8]| [&id.to_be_bytes()[..], rest].concat();
    let mut handle = Vec::new();
    string(&mut handle, b"h");
    let mut long = 1u32.to_be_bytes().to_vec();
    string(&mut long, &[b'x'; LONG_NAME + 1]);
    string(&mut long, b"");
    long.extend([0; 4]);
    for names in [vec![0; 4], long] {
        let (_, closed) = status(0, "");
        let mut sftp = says(&[
            (HANDLE, reply(1, &handle)),
            (NAME, reply(2, &names)),
            (STATUS, reply(3, &closed)),
        ])
        .unwrap();
        let fault = sftp.list(b"/", &mut |_| true).unwrap_err();
        assert_eq!(fault.why, Why::Other, "{}", fault.words);
    }
}

#[test]
fn a_piece_that_is_too_short_or_too_long_moves_nothing_to_another_place() {
    let words = |id: u32, bytes: &[u8]| {
        let mut out = id.to_be_bytes().to_vec();
        string(&mut out, bytes);
        out
    };
    let mut packets = vec![(HANDLE, words(1, b"h")), (DATA, words(2, b"first"))];
    packets.extend((3..10).map(|id| (DATA, words(id, b"later"))));
    let mut sftp = says(&packets).unwrap();
    assert_eq!(sftp.read(b"/a", 0, PIECE).unwrap(), b"first");
    packets[1] = (DATA, words(2, &[b'x'; BLOCK + 1]));
    let mut sftp = says(&packets).unwrap();
    assert_eq!(sftp.read(b"/a", 0, PIECE).unwrap_err().why, Why::Lost);
}

#[test]
fn a_server_that_says_nothing_more_is_not_waited_for() {
    let (from, mut answers) = pipe().unwrap();
    send(&mut answers, VERSION, &3u32.to_be_bytes());
    let mut sftp = Sftp::open(Box::new(from), Box::new(std::io::sink())).unwrap();
    assert_eq!(sftp.from.patience, Some(PATIENCE));
    sftp.from.patience = Some(Duration::from_millis(10));
    assert_eq!(sftp.facts(b"/a").unwrap_err().why, Why::Lost);
    drop(answers);
}

#[test]
fn a_connection_that_went_is_told_as_one() {
    let mut sftp = says(&[]).unwrap();
    assert_eq!(sftp.facts(b"/a").unwrap_err().why, Why::Lost);
    assert_eq!(sftp.facts(b"/a").unwrap_err().why, Why::Lost);
}
