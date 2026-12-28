//! A server of the test on 127.0.0.1. No other network is touched.
use super::super::fake::Tree;
use super::*;
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

#[derive(Clone, Default)]
pub(crate) struct Server {
    pub tree: Tree,
    /// It has the newer lists and connections.
    pub modern: bool,
    /// What it was told, the password too.
    pub heard: Arc<Mutex<Vec<String>>>,
}

impl Server {
    pub(crate) fn heard(&self) -> Vec<String> {
        self.heard.lock().unwrap().clone()
    }

    /// Answers `times` connections, one after the other.
    pub(crate) fn start(&self, times: usize) -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = self.clone();
        std::thread::spawn(move || {
            for _ in 0..times {
                let (stream, _) = listener.accept().unwrap();
                server.answer(stream);
            }
        });
        port
    }

    fn answer(&self, stream: TcpStream) {
        let mut tree = self.tree.clone();
        let mut out = stream.try_clone().unwrap();
        let mut say = move |text: &str| out.write_all(format!("{text}\r\n").as_bytes()).is_ok();
        let mut lines = BufReader::new(stream);
        let (mut data, mut rest, mut from) = (None::<TcpListener>, 0u64, Vec::new());
        let mut at = b"/".to_vec();
        say("220-Welcome\r\n220 made up");
        while let Ok(Some(text)) = line(&mut lines) {
            let text = String::from_utf8_lossy(&text).into_owned();
            self.heard.lock().unwrap().push(text.clone());
            let (word, with) = text.split_once(' ').unwrap_or((&text, ""));
            let path = with.as_bytes();
            let result = |done: Done<()>| match done {
                Ok(()) => "250 done",
                Err(_) => "550 no",
            };
            let open = |data: &mut Option<TcpListener>| data.take().unwrap().accept().unwrap().0;
            let good = match word {
                "USER" => say("331 password"),
                "PASS" if with == "right" => say("230 in"),
                "PASS" => say(&format!("530 not {with}")),
                "FEAT" if self.modern => {
                    say("211-Features\r\n MLST type*;size*;modify*;\r\n UTF8\r\n211 End")
                }
                "FEAT" => say("502 what"),
                "OPTS" | "TYPE" => say("200 ok"),
                "PWD" => say("257 \"/\" is where you are"),
                "CWD" => {
                    let there = tree.facts(path).is_ok_and(|e| e.kind == Kind::Folder);
                    at = path.to_vec();
                    say(if there { "250 ok" } else { "550 no" })
                }
                "EPSV" if !self.modern => say("500 what"),
                "EPSV" | "PASV" => {
                    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
                    let port = listener.local_addr().unwrap().port();
                    data = Some(listener);
                    match word {
                        "EPSV" => say(&format!("229 here (|||{port}|)")),
                        // Another computer's address, as an attacker would name one.
                        _ => say(&format!(
                            "227 here (192,0,2,7,{},{})",
                            port >> 8,
                            port & 255
                        )),
                    }
                }
                "MLSD" | "LIST" => {
                    say("150 list");
                    let mut to = open(&mut data);
                    tree.list(&at.clone(), &mut |batch| {
                        for e in batch {
                            let name = String::from_utf8_lossy(&e.name).into_owned();
                            let size = e.size.unwrap_or(0);
                            let folder = e.kind == Kind::Folder;
                            let row = if word == "MLSD" {
                                let kind = if folder { "dir" } else { "file" };
                                format!("type={kind};size={size};modify=20260102030405; {name}\r\n")
                            } else {
                                let kind = if folder { 'd' } else { '-' };
                                format!(
                                    "{kind}rw-r--r-- 1 ada users {size:>8} Jan  2  2026 {name}\r\n"
                                )
                            };
                            let _ = to.write_all(row.as_bytes());
                        }
                        true
                    })
                    .unwrap();
                    drop(to);
                    say("226 done")
                }
                "MLST" => match tree.facts(path) {
                    Ok(e) => {
                        let kind = if e.kind == Kind::Folder {
                            "dir"
                        } else {
                            "file"
                        };
                        let size = e.size.unwrap_or(0);
                        say(&format!(
                            "250-Facts\r\n type={kind};size={size}; {with}\r\n250 End"
                        ))
                    }
                    Err(_) => say("550 no"),
                },
                "REST" => {
                    rest = with.parse().unwrap();
                    say("350 go on")
                }
                "RETR" => match tree.read(path, std::mem::take(&mut rest), usize::MAX >> 1) {
                    Ok(bytes) => {
                        say("150 data");
                        let sent = open(&mut data).write_all(&bytes);
                        say(if sent.is_ok() { "226 done" } else { "426 cut" })
                    }
                    Err(_) => say("550 no"),
                },
                "STOR" | "APPE" => {
                    let begin = match tree.file(with) {
                        Some(bytes) if word == "APPE" => bytes.len() as u64,
                        _ => {
                            tree.put(with, b"");
                            0
                        }
                    };
                    say("150 data");
                    let mut bytes = Vec::new();
                    open(&mut data).read_to_end(&mut bytes).unwrap();
                    tree.write(path, begin, &bytes).unwrap();
                    say("226 done")
                }
                "MKD" => say(result(tree.make_folder(path))),
                "RMD" => say(result(tree.delete(path, true))),
                "DELE" => say(result(tree.delete(path, false))),
                "RNFR" => {
                    from = path.to_vec();
                    say("350 to what")
                }
                "RNTO" => say(result(tree.rename(&from, path))),
                other => panic!("{other}"),
            };
            if !good {
                return;
            }
        }
    }
}

fn open(server: &Server) -> Ftp {
    let mut ftp = Ftp::connect("127.0.0.1", server.start(1)).unwrap();
    ftp.login("ada", "right").unwrap();
    ftp
}

#[test]
fn both_kinds_of_server_are_listed_read_and_written() {
    for modern in [true, false] {
        let server = Server {
            tree: Tree::new(&["/pub/", "/pub/a b.txt", "/pub/sub/"]),
            modern,
            ..Server::default()
        };
        let mut ftp = open(&server);
        assert_eq!(ftp.first().unwrap(), b"/");
        let mut all = Vec::new();
        ftp.list(b"/pub", &mut |batch| {
            all.extend(batch);
            true
        })
        .unwrap();
        let all: Vec<_> = all
            .iter()
            .map(|e| (e.name.as_slice(), e.kind, e.time))
            .collect();
        let day = if modern { 1_767_323_045 } else { 1_767_312_000 };
        assert_eq!(
            all,
            [
                (&b"a b.txt"[..], Kind::File, Some(day)),
                (b"sub", Kind::Folder, Some(day))
            ]
        );
        assert_eq!(ftp.read(b"/pub/a b.txt", 5, 3).unwrap(), b"a b");
        assert_eq!(ftp.facts(b"/pub/a b.txt").unwrap().size, Some(12));
        assert_eq!(ftp.facts(b"/pub/none").unwrap_err().why, Why::NotFound);

        ftp.make_file(b"/pub/n").unwrap();
        ftp.write(b"/pub/n", 0, b"one ").unwrap();
        ftp.write(b"/pub/n", 4, b"two ").unwrap();
        ftp.close().unwrap();
        // After another thing it goes on behind what is there, and nowhere else.
        ftp.write(b"/pub/n", 8, b"three").unwrap();
        ftp.close().unwrap();
        assert!(ftp.write(b"/pub/n", 2, b"x").is_err());
        assert_eq!(server.tree.file("/pub/n").unwrap(), b"one two three");

        ftp.make_folder(b"/pub/m").unwrap();
        ftp.rename(b"/pub/n", b"/pub/m/n").unwrap();
        ftp.delete(b"/pub/m/n", false).unwrap();
        ftp.delete(b"/pub/m", true).unwrap();
        assert_eq!(server.tree.paths(), ["/pub", "/pub/a b.txt", "/pub/sub"]);
    }
}

#[test]
fn nothing_is_stored_over_what_is_there() {
    for modern in [true, false] {
        let server = Server {
            tree: Tree::new(&["/a.txt", "/b"]),
            modern,
            ..Server::default()
        };
        let mut ftp = open(&server);
        // A server on Windows has one file for both.
        for name in [&b"/a.txt"[..], b"/A.TXT"] {
            assert_eq!(ftp.make_file(name).unwrap_err().why, Why::Exists);
            assert_eq!(ftp.rename(b"/b", name).unwrap_err().why, Why::Exists);
        }
        assert!(
            !server
                .heard()
                .iter()
                .any(|h| h.starts_with("STOR") || h.starts_with("RN"))
        );
        ftp.rename(b"/b", b"/B").unwrap();
        // Where large and small letters are told apart, both can be there.
        server.tree.put("/b", b"another");
        ftp.names = None;
        for (from, to) in [(b"/b", b"/B"), (b"/B", b"/b")] {
            assert_eq!(ftp.rename(from, to).unwrap_err().why, Why::Exists);
        }
        let sent = server
            .heard()
            .iter()
            .filter(|h| h.starts_with("RNTO"))
            .count();
        assert_eq!(sent, 1);
    }
}

#[test]
fn a_file_in_a_large_folder_is_found_and_dates_of_no_calendar_are_none() {
    let names: Vec<String> = (0..1200).map(|n| format!("/f{n:04}")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let server = Server {
        tree: Tree::new(&names),
        ..Server::default()
    };
    let mut ftp = open(&server);
    for name in ["/f0003", "/f0499", "/f1199"] {
        assert!(ftp.facts(name.as_bytes()).is_ok(), "{name}");
    }
    let long = i64::MAX;
    for line in [
        format!("-rw- 1 a b 1 Jan 1 {long}:{long} x"),
        format!("-rw- 1 a b 1 Jan 1 {long} x"),
        format!("01-31-{long}  {long}:05PM   17 x"),
    ] {
        let time = listed(line.as_bytes(), 0).and_then(|e| e.time);
        assert_eq!(time, None, "{line}");
    }
}

#[test]
fn a_list_with_a_line_without_an_end_is_no_whole_one() {
    let long = format!("/{}", "x".repeat(LONG_NAME + 2000));
    let server = Server {
        tree: Tree::new(&[&long]),
        ..Server::default()
    };
    let mut ftp = open(&server);
    assert!(ftp.list(b"/", &mut |_| true).is_err());
}

#[test]
fn a_name_with_a_line_end_is_no_command() {
    let server = Server {
        tree: Tree::new(&["/a"]),
        ..Server::default()
    };
    let mut ftp = open(&server);
    for path in [&b"/x\r\nDELE /a"[..], b"/x\nDELE /a", b"/x\0"] {
        assert!(ftp.delete(path, false).is_err());
        assert!(ftp.read(path, 0, 1).is_err());
    }
    ftp.facts(b"/a").unwrap();
    assert!(server.tree.file("/a").is_some());
    assert!(!server.heard().iter().any(|h| h.starts_with("DELE")));
}

#[test]
fn a_wrong_password_is_told_without_it() {
    let server = Server::default();
    let mut ftp = Ftp::connect("127.0.0.1", server.start(1)).unwrap();
    let fault = ftp.login("ada", "SECRET").unwrap_err();
    assert_eq!(fault.why, Why::Login);
    assert!(!fault.words.contains("SECRET"));
}

#[test]
fn the_ports_are_read_and_no_address() {
    assert_eq!(extended_port(b"Entering (|||6446|)"), Some(6446));
    assert_eq!(
        old_port(b"Entering Passive Mode (10,0,0,1,25,46)."),
        Some(25 * 256 + 46)
    );
    for no in ["", "(|||0|)", "(|||70000|)", "|||1|"] {
        assert_eq!(extended_port(no.as_bytes()), None, "{no}");
    }
    for no in ["", "1,2,3,4,5", "1,2,3,4,0,0", "1,2,3,4,5,600"] {
        assert_eq!(old_port(no.as_bytes()), None, "{no}");
    }
}

#[test]
fn lists_for_people_are_read_as_far_as_they_can_be() {
    let now = 1_767_323_045; // 2026-01-02
    let read = |line: &str| {
        let e = listed(line.as_bytes(), now)?;
        let name = String::from_utf8(e.name).unwrap();
        Some((name, e.kind, e.size, e.time))
    };
    let day = |y, m, d| seconds([y, m, d], 0);
    assert_eq!(
        read("-rw-r--r--   1 ada  users     120 Feb 29  2024 a  b "),
        Some(("a  b ".into(), Kind::File, Some(120), day(2024, 2, 29)))
    );
    assert_eq!(
        read("drwxr-xr-x 2 ada 4096 Dec 31 01:00 d"),
        Some((
            "d".into(),
            Kind::Folder,
            None,
            day(2025, 12, 31).map(|t| t + 3600)
        ))
    );
    assert_eq!(
        read("lrwxrwxrwx 1 0 0 9 Jan  1  2020 l -> /etc/passwd")
            .unwrap()
            .0,
        "l"
    );
    assert_eq!(
        read("01-31-26  12:05AM       <DIR>          My files"),
        Some((
            "My files".into(),
            Kind::Folder,
            None,
            day(2026, 1, 31).map(|t| t + 300)
        ))
    );
    assert_eq!(read("01-31-2026  04:05PM   17 a.txt").unwrap().2, Some(17));
    for no in ["", "total 12", "-rw-r--r--", "x", "- - - - -", "9 9 9 9"] {
        assert_eq!(read(no), None, "{no}");
    }
    assert_eq!(
        listed(b"-rwxr-x--- 1 a b 1 Jan 1 2020 x", now)
            .unwrap()
            .rights,
        Some(0o750)
    );
    assert_eq!(stamp("19700101000000"), Some(0));
    assert_eq!(stamp("20260102030405.123"), Some(now));
    assert_eq!(stamp("20261302030405"), None);
}
