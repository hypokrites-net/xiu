//! Each test starts its own server on the loopback address and ends it. The certificates are made at each start and
//! no system trusts them: on Linux a test hands its own list of trusted ones in, on Windows there is no way to.

use super::*;
use ring::rand::SystemRandom;
use ring::signature::{ECDSA_P256_SHA256_ASN1_SIGNING, EcdsaKeyPair, KeyPair};
use rustls::pki_types::{CertificateDer, PrivatePkcs8KeyDer};
use rustls::{ServerConfig, ServerConnection, StreamOwned};
use std::io::Read;
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::Instant;

trait Peer: Read + Write {
    fn say(&mut self, text: &str) {
        // The other side may have gone, and in some tests it should.
        let _ = self.write_all(text.as_bytes()).and_then(|()| self.flush());
    }

    /// Says nothing more until the other side goes.
    fn wait(&mut self) {
        while matches!(self.read(&mut [0; 64]), Ok(1..)) {}
    }
}

impl<T: Read + Write> Peer for T {}

struct Server {
    port: u16,
    seen: Arc<Mutex<Vec<String>>>,
    end: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Server {
    fn plain(answer: impl Fn(&str, &mut dyn Peer) + Send + 'static) -> Server {
        Server::start(None, answer)
    }

    fn start(
        tls: Option<Arc<ServerConfig>>,
        answer: impl Fn(&str, &mut dyn Peer) + Send + 'static,
    ) -> Server {
        let listener = TcpListener::bind("127.0.0.1:0").expect("a port on the loopback address");
        let port = listener.local_addr().expect("its number").port();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let end = Arc::new(AtomicBool::new(false));
        let (seen_there, end_there) = (seen.clone(), end.clone());
        let thread = std::thread::spawn(move || {
            for tcp in listener.incoming() {
                if end_there.load(Ordering::SeqCst) {
                    return;
                }
                let Ok(mut tcp) = tcp else { continue };
                let most = Some(Duration::from_secs(20));
                tcp.set_read_timeout(most).expect("a time limit");
                tcp.set_write_timeout(most).expect("a time limit");
                match &tls {
                    None => {
                        serve(&mut tcp, &seen_there, &answer);
                        let _ = tcp.shutdown(Shutdown::Write);
                    }
                    Some(config) => {
                        let connection =
                            ServerConnection::new(config.clone()).expect("a TLS server");
                        let mut stream = StreamOwned::new(connection, tcp);
                        serve(&mut stream, &seen_there, &answer);
                        let last = seen_there.lock().unwrap().last().cloned();
                        // As when somebody on the line cuts it: TLS itself does not say goodbye.
                        if !last.is_some_and(|request| request.starts_with("GET /cut ")) {
                            stream.conn.send_close_notify();
                            let _ = stream.flush();
                        }
                    }
                }
            }
        });
        Server {
            port,
            seen,
            end,
            thread: Some(thread),
        }
    }

    fn at(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}{path}", self.port)
    }

    fn seen(&self) -> Vec<String> {
        self.seen.lock().unwrap().clone()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.end.store(true, Ordering::SeqCst);
        // Wakes the thread that waits for the next connection.
        let _ = TcpStream::connect(("127.0.0.1", self.port));
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn serve(stream: &mut impl Peer, seen: &Mutex<Vec<String>>, answer: &impl Fn(&str, &mut dyn Peer)) {
    let mut request = Vec::new();
    let mut byte = [0];
    while !request.ends_with(b"\r\n\r\n") {
        match stream.read(&mut byte) {
            Ok(1) => request.push(byte[0]),
            _ => return,
        }
    }
    let request = String::from_utf8(request).expect("a request in ASCII");
    seen.lock().unwrap().push(request.clone());
    answer(&request, stream);
}

/// Short enough for a test, long enough for a busy computer.
fn settings() -> Settings {
    let mut settings = Settings::new();
    settings.limits = Limits {
        page: 1000,
        headers: 4000,
        connect: Duration::from_secs(10),
        silent: Duration::from_secs(10),
    };
    settings
}

fn get(address: &str) -> Result<Page, Error> {
    get_with(&settings(), address)
}

fn get_with(settings: &Settings, address: &str) -> Result<Page, Error> {
    fetch_with(
        settings,
        &Request {
            address,
            ..Request::default()
        },
        &Stop::new(),
        &mut (),
    )
}

/// The error for an answer that is always the same.
fn refused(answer: &'static str) -> Error {
    let server = Server::plain(move |_, peer| peer.say(answer));
    get(&server.at("/")).expect_err(answer)
}

fn gzip(bytes: &[u8]) -> Vec<u8> {
    let mut gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::best());
    gzip.write_all(bytes).unwrap();
    gzip.finish().unwrap()
}

/// A proxy that does not open the way to the server speaks without any certificate: what it says is not the page, and
/// where it leads to is not the server's word.
#[cfg(windows)]
#[test]
fn what_a_proxy_says_is_not_the_page() {
    for answer in [
        "HTTP/1.1 403 No\r\nContent-Length: 5\r\n\r\nproxy",
        "HTTP/1.1 302 Found\r\nLocation: https://other.invalid/\r\nContent-Length: 5\r\n\r\nproxy",
        "HTTP/1.1 407 No\r\nProxy-Authenticate: Basic realm=\"a\"\r\nContent-Length: 5\r\n\r\nproxy",
    ] {
        let server = Server::plain(move |_, peer| peer.say(answer));
        let mut settings = settings();
        settings.proxy = Some(format!("127.0.0.1:{}", server.port));
        let result = get_with(&settings, "https://example.invalid/");
        assert!(server.seen()[0].starts_with("CONNECT example.invalid:443 "));
        let error = result.expect_err(answer);
        assert!(
            // The last one is WinHTTP's own refusal of a redirect in this place.
            matches!(
                error,
                Error::ProxyRefused | Error::ProxySignIn | Error::BadAnswer(_)
            ),
            "{answer:?}: {error:?}"
        );
    }
}

/// The time to connect goes on behind a proxy: the way through it is not yet the connection to the server.
#[cfg(windows)]
#[test]
fn a_proxy_does_not_stretch_the_time_to_connect() {
    let server = Server::plain(|_, peer| {
        peer.say("HTTP/1.1 200 OK\r\n\r\n");
        peer.wait();
    });
    let mut settings = settings();
    settings.limits.connect = Duration::from_millis(500);
    settings.proxy = Some(format!("127.0.0.1:{}", server.port));
    let start = Instant::now();
    let error = get_with(&settings, "https://example.invalid/").unwrap_err();
    assert_eq!(error, Error::ConnectTooSlow);
    assert!(start.elapsed() < Duration::from_secs(8));
}

/// Says yes or no to each redirect that leaves, and keeps what it was told.
#[derive(Default)]
struct Asked {
    yes: bool,
    leaving: Vec<(String, String)>,
    progress: Vec<Progress>,
}

impl Caller for Asked {
    fn progress(&mut self, progress: Progress) {
        self.progress.push(progress);
    }

    fn may_leave(&mut self, from: &Url, to: &Url) -> bool {
        self.leaving.push((from.to_string(), to.to_string()));
        self.yes
    }
}

/// The numbers are a promise to whoever opens a page; the other tests use smaller ones.
#[test]
fn the_limits_are_the_promised_ones() {
    let limits = Settings::new().limits;
    assert_eq!(limits.page, 64 * 1024 * 1024);
    assert_eq!(limits.headers, 64 * 1024);
    assert_eq!(limits.connect, Duration::from_secs(10));
    assert_eq!(limits.silent, Duration::from_secs(30));
    assert_eq!(REDIRECTS, 5);
}

/// A caller draws the page from exactly these values, so each has to come through.
#[test]
fn a_page_comes_whole_with_what_is_said_about_it() {
    let server = Server::plain(|_, peer| {
        peer.say(
            "HTTP/1.1 200 OK\r\nContent-Type: Text/HTML; Charset=\"UTF-8\"\r\nETag: \"a1\"\r\n\
             Last-Modified: Sat, 26 Dec 2026 10:00:00 GMT\r\nContent-Length: 5\r\n\r\nhello",
        );
    });
    let mut caller = Asked::default();
    let address = server.at("/a%20b?c=d#e");
    let request = Request {
        address: &address,
        ..Request::default()
    };
    let stop = Stop::new();
    let page = fetch_with(&settings(), &request, &stop, &mut caller).unwrap();
    assert!(
        stop.lock().hooks.is_empty(),
        "a stop that is kept for many pages does not grow"
    );
    assert_eq!(page.status, 200);
    assert_eq!(page.bytes, b"hello");
    assert_eq!(page.address.as_str(), address);
    assert_eq!(page.media_type.as_deref(), Some("text/html"));
    assert_eq!(page.charset.as_deref(), Some("utf-8"));
    assert_eq!(page.etag.as_deref(), Some("\"a1\""));
    assert_eq!(
        page.last_modified.as_deref(),
        Some("Sat, 26 Dec 2026 10:00:00 GMT")
    );
    assert_eq!(
        caller.progress.last(),
        Some(&Progress {
            received: 5,
            total: Some(5)
        })
    );
    assert!(
        server.seen()[0].starts_with("GET /a%20b?c=d HTTP/1.1\r\n"),
        "the fragment stays here"
    );
}

/// What a server learns: that it is Xiu, and nothing of the system, the user or an earlier page.
#[test]
fn a_request_says_nothing_about_the_user() {
    let server = Server::plain(|request, peer| {
        if request.starts_with("GET /first ") {
            peer.say("HTTP/1.1 302 Found\r\nSet-Cookie: a=b; Path=/\r\nLocation: /second\r\nContent-Length: 0\r\n\r\n");
        } else {
            peer.say("HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n");
        }
    });
    get(&server.at("/first")).unwrap();
    let seen = server.seen();
    assert_eq!(seen.len(), 2);
    for request in seen {
        let mut lines: Vec<_> = request
            .lines()
            .skip(1)
            .filter(|line| !line.is_empty())
            .map(str::to_lowercase)
            .collect();
        lines.sort();
        let agent = format!("user-agent: xiu/{}", xiu_command::VERSION);
        let host = format!("host: 127.0.0.1:{}", server.port);
        assert_eq!(
            lines,
            [
                "accept-encoding: gzip",
                "accept: */*",
                "connection: close",
                host.as_str(),
                agent.as_str()
            ]
        );
    }
}

/// Without encryption anybody on the way could change the page, and a password in an address ends up in lists.
#[test]
fn only_https_addresses_without_a_sign_in_are_asked() {
    for (address, error) in [
        ("http://example.invalid/", Error::NotHttps),
        // a name can lead to any computer, so it does not count as this one
        ("http://localhost/", Error::NotHttps),
        ("ftp://example.invalid/", Error::NotHttps),
        ("file:///etc/hostname", Error::NotHttps),
        ("https://user@example.invalid/", Error::SignInAddress),
        ("https://:word@example.invalid/", Error::SignInAddress),
        ("https://example.invalid:0/", Error::BadAddress),
        ("https://", Error::BadAddress),
        ("example.invalid", Error::BadAddress),
    ] {
        let request = Request {
            address,
            ..Request::default()
        };
        assert_eq!(
            fetch(&request, &Stop::new(), &mut ()).unwrap_err(),
            error,
            "{address}"
        );
    }
}

/// A caller with a kept page asks whether it is still good, and the server needs to send it only if not.
#[test]
fn a_kept_page_is_asked_for_with_its_etag_and_date() {
    let server = Server::plain(|_, peer| {
        peer.say("HTTP/1.1 304 Not Modified\r\nETag: \"a1\"\r\nContent-Length: 9\r\n\r\n")
    });
    let address = server.at("/");
    let date = Some("Sat, 26 Dec 2026 10:00:00 GMT");
    let request = Request {
        address: &address,
        etag: Some("\"a1\""),
        last_modified: date,
    };
    let page = fetch_with(&settings(), &request, &Stop::new(), &mut ()).unwrap();
    assert_eq!((page.status, page.bytes.len()), (304, 0));
    let seen = server.seen();
    assert!(
        seen[0].contains("\r\nIf-None-Match: \"a1\"\r\n"),
        "{seen:?}"
    );
    assert!(
        seen[0].contains("\r\nIf-Modified-Since: Sat, 26 Dec 2026 10:00:00 GMT\r\n"),
        "{seen:?}"
    );
}

/// The values belong to the address that was asked: elsewhere they are wrong, and a mark to know the user by.
#[test]
fn a_redirect_does_not_get_the_etag() {
    let server = Server::plain(|request, peer| {
        peer.say(match request.starts_with("GET /first ") {
            true => "HTTP/1.1 301 Moved\r\nLocation: /second\r\nContent-Length: 0\r\n\r\n",
            false => "HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n",
        });
    });
    let address = server.at("/first");
    let request = Request {
        address: &address,
        etag: Some("\"a1\""),
        last_modified: None,
    };
    fetch_with(&settings(), &request, &Stop::new(), &mut ()).unwrap();
    let seen = server.seen();
    assert!(
        seen[0].contains("If-None-Match") && !seen[1].contains("If-None-Match"),
        "{seen:?}"
    );
}

/// A kept value with a line break would add headers of its own to the request.
#[test]
fn a_kept_value_with_a_line_break_is_not_sent() {
    for value in ["a\r\nCookie: b", "a\nb", "", "\u{e9}"] {
        for (etag, last_modified) in [(Some(value), None), (None, Some(value))] {
            let request = Request {
                address: "https://127.0.0.1:1/",
                etag,
                last_modified,
            };
            assert_eq!(
                fetch(&request, &Stop::new(), &mut ()).unwrap_err(),
                Error::BadCondition,
                "{value:?}"
            );
        }
    }
}

/// A server could send in a circle for ever; five steps are enough for honest ones.
#[test]
fn five_redirects_are_followed_and_a_sixth_is_not() {
    let server = Server::plain(|request, peer| {
        let number: u32 = request[5..].split(' ').next().unwrap().parse().unwrap();
        match number {
            0 => peer.say("HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok"),
            _ => peer.say(&format!(
                "HTTP/1.1 302 Found\r\nLocation: {}\r\nContent-Length: 0\r\n\r\n",
                number - 1
            )),
        }
    });
    let page = get(&server.at("/5")).unwrap();
    assert_eq!(
        (page.address.path(), page.bytes.as_slice()),
        ("/0", b"ok".as_slice())
    );
    assert_eq!(server.seen().len(), 6);
    assert_eq!(get(&server.at("/6")).unwrap_err(), Error::TooManyRedirects);
    assert_eq!(server.seen().len(), 12, "the seventh address is not asked");
}

/// A redirect is an address from a stranger: the rules for the first one hold for it too.
#[test]
fn a_redirect_leads_only_to_https_and_without_a_sign_in() {
    for (answer, error) in [
        (
            "HTTP/1.1 302 Found\r\nLocation: http://example.invalid/\r\n\r\n",
            Error::NotHttps,
        ),
        (
            "HTTP/1.1 302 Found\r\nLocation: file:///etc/hostname\r\n\r\n",
            Error::NotHttps,
        ),
        (
            "HTTP/1.1 302 Found\r\nLocation: https://a:b@example.invalid/\r\n\r\n",
            Error::SignInAddress,
        ),
        (
            "HTTP/1.1 302 Found\r\nLocation: /a\r\nLocation: /b\r\n\r\n",
            Error::BadAnswer("two different redirects"),
        ),
    ] {
        let server = Server::plain(move |_, peer| peer.say(answer));
        let mut caller = Asked {
            yes: true,
            ..Asked::default()
        };
        let address = server.at("/");
        let request = Request {
            address: &address,
            ..Request::default()
        };
        assert_eq!(
            fetch_with(&settings(), &request, &Stop::new(), &mut caller).unwrap_err(),
            error,
            "{answer}"
        );
    }
}

/// Another server learns of the visit only if the caller agrees; another port is another server.
#[test]
fn the_caller_decides_whether_a_redirect_leaves() {
    let there =
        Server::plain(|_, peer| peer.say("HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nthere"));
    let place = there.at("/x");
    let here = Server::plain(move |_, peer| {
        peer.say(&format!(
            "HTTP/1.1 307 Temporary\r\nLocation: {place}\r\nContent-Length: 0\r\n\r\n"
        ));
    });
    assert_eq!(
        get(&here.at("/")).unwrap_err(),
        Error::LeftOrigin,
        "a caller that does not say is a no"
    );
    let address = here.at("/");
    let request = Request {
        address: &address,
        ..Request::default()
    };
    let mut caller = Asked::default();
    assert_eq!(
        fetch_with(&settings(), &request, &Stop::new(), &mut caller).unwrap_err(),
        Error::LeftOrigin
    );
    assert_eq!(caller.leaving, [(address.clone(), there.at("/x"))]);
    assert!(there.seen().is_empty(), "nothing is sent before the answer");
    caller.yes = true;
    let page = fetch_with(&settings(), &request, &Stop::new(), &mut caller).unwrap();
    assert_eq!(
        (page.address.as_str(), page.bytes.as_slice()),
        (there.at("/x").as_str(), b"there".as_slice())
    );
}

/// A question for a password is a page like any other: nothing answers it, not even the system's own sign-in.
#[test]
fn a_401_is_an_answer() {
    for scheme in ["Basic realm=\"a\"", "Negotiate", "NTLM"] {
        let server = Server::plain(move |_, peer| {
            peer.say(&format!(
                "HTTP/1.1 401 No\r\nWWW-Authenticate: {scheme}\r\nContent-Length: 4\r\n\r\nwho?"
            ));
        });
        let page = get(&server.at("/")).unwrap();
        assert_eq!(
            (page.status, page.bytes.as_slice()),
            (401, b"who?".as_slice())
        );
        let seen = server.seen();
        assert!(
            seen.len() == 1 && !seen[0].contains("uthorization"),
            "{scheme}: {seen:?}"
        );
    }
}

/// What a proxy says must not stand there as the page of the server.
#[test]
fn a_proxy_that_asks_for_a_sign_in_is_an_error() {
    let answer =
        "HTTP/1.1 407 No\r\nProxy-Authenticate: Basic realm=\"a\"\r\nContent-Length: 1\r\n\r\nx";
    assert_eq!(refused(answer), Error::ProxySignIn);
}

/// A page may be as large as the limit and not one byte larger, whether the server says its size or not.
#[test]
fn a_page_ends_at_its_limit() {
    let server = Server::plain(|request, peer| {
        let (way, size) = request[5..]
            .split(' ')
            .next()
            .unwrap()
            .split_once('/')
            .unwrap();
        let size: usize = size.parse().unwrap();
        let body = "x".repeat(size);
        match way {
            "length" => peer.say(&format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {size}\r\n\r\n{body}"
            )),
            "chunks" => {
                let half = size / 2;
                let (a, b) = body.split_at(half);
                let sizes = (half, size - half);
                peer.say("HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n");
                peer.say(&format!(
                    "{:x}\r\n{a}\r\n{:X};a=b\r\n{b}\r\n0\r\nA: b\r\n\r\n",
                    sizes.0, sizes.1
                ));
            }
            _ => peer.say(&format!("HTTP/1.1 200 OK\r\n\r\n{body}")),
        }
    });
    for way in ["length", "chunks", "close"] {
        assert_eq!(
            get(&server.at(&format!("/{way}/1000"))).map(|page| page.bytes.len()),
            Ok(1000),
            "{way}"
        );
        let error = get(&server.at(&format!("/{way}/1001"))).map(|page| page.bytes.len());
        assert_eq!(error, Err(Error::TooLarge), "{way}");
    }
}

/// A size that is too large is known before the page, so the page is not waited for.
#[test]
fn a_page_that_says_it_is_too_large_is_not_read() {
    let server = Server::plain(|_, peer| {
        peer.say("HTTP/1.1 200 OK\r\nContent-Length: 1001\r\n\r\n");
        peer.wait();
    });
    let start = Instant::now();
    assert_eq!(get(&server.at("/")).unwrap_err(), Error::TooLarge);
    assert!(start.elapsed() < Duration::from_secs(8));
    // One more than fits into 64 bits; Windows calls it broken by itself.
    let error = refused("HTTP/1.1 200 OK\r\nContent-Length: 18446744073709551616\r\n\r\n");
    assert!(
        matches!(error, Error::TooLarge | Error::BadAnswer(_)),
        "{error:?}"
    );
}

fn gzip_server(body: Vec<u8>) -> Server {
    Server::plain(move |_, peer| {
        peer.say(&format!(
            "HTTP/1.1 200 OK\r\nContent-Encoding: gzip\r\nContent-Length: {}\r\n\r\n",
            body.len()
        ));
        let _ = peer.write_all(&body);
    })
}

/// A thousand bytes can unpack into gigabytes, so the limit counts what comes out as well.
#[test]
fn gzip_is_undone_up_to_the_limit() {
    let most = vec![b'x'; 1000];
    assert_eq!(get(&gzip_server(gzip(&most)).at("/")).unwrap().bytes, most);
    let bomb = gzip(&vec![b'x'; 100_000]);
    assert!(bomb.len() < 1000, "on the wire it is small");
    assert_eq!(
        get(&gzip_server(bomb).at("/")).unwrap_err(),
        Error::TooLarge
    );
}

/// Half a page must not pass for the whole one, also where only gzip shows that something is missing.
#[test]
fn broken_gzip_is_an_error() {
    let whole = gzip(b"a page that is long enough to be cut");
    let broken = Error::BadAnswer("its gzip cannot be unpacked");
    assert_eq!(
        get(&gzip_server(whole[..whole.len() - 9].to_vec()).at("/")).unwrap_err(),
        broken
    );
    assert_eq!(
        get(&gzip_server(b"no gzip at all".to_vec()).at("/")).unwrap_err(),
        broken
    );
    let other = "HTTP/1.1 200 OK\r\nContent-Encoding: br\r\nContent-Length: 1\r\n\r\nx";
    assert_eq!(
        refused(other),
        Error::BadAnswer("an encoding that was not asked for")
    );
}

/// A connection that breaks early leaves half a page, and only the length tells.
#[test]
fn a_length_that_lies_is_an_error() {
    assert_eq!(
        refused("HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\nhello"),
        Error::CutOff
    );
    // Two programs on the way could each believe another one.
    let two = "HTTP/1.1 200 OK\r\nContent-Length: 5\r\nContent-Length: 6\r\n\r\nhello!";
    assert!(matches!(refused(two), Error::BadAnswer(_)));
    let both = "HTTP/1.1 200 OK\r\nContent-Length: 5\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n0\r\n\r\n";
    assert!(matches!(refused(both), Error::BadAnswer(_)));
    let word = "HTTP/1.1 200 OK\r\nContent-Length: five\r\n\r\nhello";
    assert!(matches!(refused(word), Error::BadAnswer(_)));
}

/// What comes after the said length is not part of the page.
#[test]
fn more_than_the_said_length_is_left_out() {
    let server = Server::plain(|_, peer| {
        peer.say("HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello and more")
    });
    assert_eq!(get(&server.at("/")).unwrap().bytes, b"hello");
}

/// A chunk that is cut or has no proper size must not end up as a page with a hole.
#[test]
fn broken_chunks_are_an_error() {
    for chunks in [
        "zz\r\nhello\r\n0\r\n\r\n",
        "5\r\nhel",
        "5\r\nhello\r\n",
        "5\r\nhelloXX0\r\n\r\n",
        "\r\nhello\r\n0\r\n\r\n",
        "11111111111111111\r\nhello\r\n0\r\n\r\n",
    ] {
        let server = Server::plain(move |_, peer| {
            peer.say(&format!(
                "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n{chunks}"
            ));
        });
        let result = get(&server.at("/")).map(|page| String::from_utf8(page.bytes));
        assert!(result.is_err(), "{chunks:?} gave {result:?}");
    }
}

/// A header that goes on in the next line, or half a line break in it, can hide another header.
#[test]
fn a_header_with_a_line_break_is_an_error() {
    let broken = Err(Error::BadAnswer("a header with a line break"));
    for head in [
        "A: b\r\n c: d\r\n",
        "A: b\r\n\tc: d\r\n",
        "A: b\nC: d\r\n",
        "A: b\rC: d\r\n",
    ] {
        let raw = format!("HTTP/1.1 200 OK\r\n{head}\r\n");
        assert_eq!(
            Head::parse(raw.as_bytes()).map(|head| head.fields),
            broken,
            "{head:?}"
        );
    }
    assert!(Head::parse(b"HTTP/1.1 200 OK\r\nA: b\0c\r\n\r\n").is_err());
    assert!(Head::parse(b"HTTP/1.1 200 OK\r\nno name\r\n\r\n").is_err());
    // The same in the first line would hide the first header.
    for first in ["HTTP/1.1 200 OK\nA: b", "HTTP/1.1 200 OK\rA: b"] {
        let raw = format!("{first}\r\nC: d\r\n\r\n");
        assert!(Head::parse(raw.as_bytes()).is_err(), "{first:?}");
    }
    // On the wire Windows joins such lines before anybody else sees them; what is hidden must stay a part of the value.
    let server = Server::plain(|_, peer| {
        peer.say("HTTP/1.1 200 OK\r\nA: b\r\n Content-Type: a/b\r\nContent-Length: 0\r\n\r\n");
    });
    match get(&server.at("/")) {
        Err(error) => assert!(matches!(error, Error::BadAnswer(_)), "{error:?}"),
        Ok(page) => assert!(cfg!(windows) && page.media_type.is_none()),
    }
    let half = refused("HTTP/1.1 200 OK\r\nA: b\rC: d\r\nContent-Length: 0\r\n\r\n");
    assert!(matches!(half, Error::BadAnswer(_)), "{half:?}");
}

/// Headers are kept in memory before anything is known of the page, so they have a limit of their own.
#[test]
fn headers_end_at_their_limit() {
    let server = Server::plain(|request, peer| {
        let size = request[5..].split(' ').next().unwrap().parse().unwrap();
        peer.say(&format!(
            "HTTP/1.1 200 OK\r\nContent-Length: 0\r\nA: {}\r\n\r\n",
            "x".repeat(size)
        ));
    });
    assert_eq!(get(&server.at("/3900")).unwrap().status, 200);
    assert_eq!(
        get(&server.at("/4000")).unwrap_err(),
        Error::HeadersTooLarge
    );
    assert_eq!(
        get(&server.at("/400000")).unwrap_err(),
        Error::HeadersTooLarge
    );
}

/// Something else may listen on the port, and its bytes are no page.
#[test]
fn an_answer_that_is_not_http_is_an_error() {
    for answer in [
        "220 mail.example.invalid ready\r\n\r\n",
        "HTTP/1.1 2x0 OK\r\n\r\n",
        "HTTP/1.1 999 OK\r\n\r\n",
    ] {
        let error = refused(answer);
        assert!(
            matches!(error, Error::BadAnswer(_) | Error::CutOff),
            "{answer:?}: {error:?}"
        );
    }
    let nothing = refused("");
    assert!(
        matches!(nothing, Error::BadAnswer(_) | Error::CutOff),
        "{nothing:?}"
    );
}

/// A server that sends for ever fills the memory if nobody counts.
#[test]
fn an_answer_that_never_ends_ends_at_the_limit() {
    let server = Server::plain(|_, peer| {
        peer.say("HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n");
        while peer.write_all(b"5\r\nhello\r\n").is_ok() {}
    });
    assert_eq!(get(&server.at("/")).unwrap_err(), Error::TooLarge);
}

/// A server that goes quiet, before the page or in it, must not hold the tab for ever.
#[test]
fn a_silent_server_is_given_up() {
    let server = Server::plain(|request, peer| {
        if request.starts_with("GET /half ") {
            peer.say("HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\nhello");
        }
        peer.wait();
    });
    let mut settings = settings();
    settings.limits.silent = Duration::from_millis(500);
    for path in ["/nothing", "/half"] {
        let start = Instant::now();
        assert_eq!(
            get_with(&settings, &server.at(path)).unwrap_err(),
            Error::Silent,
            "{path}"
        );
        let time = start.elapsed();
        assert!(
            time >= Duration::from_millis(400) && time < Duration::from_secs(8),
            "{path}: {time:?}"
        );
    }
}

/// One header byte now and then is never silent, so the headers have to be complete in that time.
#[test]
fn headers_that_trickle_are_given_up() {
    let server = Server::plain(|_, peer| {
        peer.say("HTTP/1.1 200 OK\r\nA: ");
        while peer.write_all(b"x").is_ok() {
            std::thread::sleep(Duration::from_millis(50));
        }
    });
    let mut settings = settings();
    settings.limits.silent = Duration::from_millis(500);
    let start = Instant::now();
    assert_eq!(
        get_with(&settings, &server.at("/")).unwrap_err(),
        Error::Silent
    );
    assert!(start.elapsed() < Duration::from_secs(8));
}

/// A slow page is a page: only silence ends it, not the time that it takes in all.
#[test]
fn a_page_that_comes_slowly_is_not_given_up() {
    let server = Server::plain(|_, peer| {
        peer.say("HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\n");
        for _ in 0..10 {
            std::thread::sleep(Duration::from_millis(300));
            peer.say("x");
        }
    });
    let mut settings = settings();
    settings.limits.silent = Duration::from_millis(2000);
    assert_eq!(
        get_with(&settings, &server.at("/")).unwrap().bytes.len(),
        10
    );
}

/// Listens and takes no connection further: the system accepts it, and then nobody speaks TLS.
fn mute() -> (TcpListener, String) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("https://{}/", listener.local_addr().unwrap());
    (listener, address)
}

/// The time to connect covers the encryption: a server can take the connection and then say nothing.
#[test]
fn a_connection_that_does_not_come_about_is_given_up() {
    let (_listener, address) = mute();
    let mut settings = settings();
    settings.limits.connect = Duration::from_millis(500);
    let start = Instant::now();
    assert_eq!(
        get_with(&settings, &address).unwrap_err(),
        Error::ConnectTooSlow
    );
    assert!(start.elapsed() < Duration::from_secs(8));
}

/// Nobody listens there, and the user should read that and not a number.
#[test]
fn no_server_is_no_connection() {
    // Not a port that was free a moment ago: another test could have it by now.
    assert_eq!(
        get("https://127.0.0.1:1/").unwrap_err(),
        Error::NoConnection
    );
}

/// A question about a step that is not taken would only confuse.
#[test]
fn a_sixth_redirect_is_not_asked_about() {
    let server = Server::plain(|request, peer| {
        let number: u32 = request[5..].split(' ').next().unwrap().parse().unwrap();
        let place = match number {
            0 => "https://other.invalid/".to_owned(),
            _ => (number - 1).to_string(),
        };
        peer.say(&format!(
            "HTTP/1.1 302 Found\r\nLocation: {place}\r\nContent-Length: 0\r\n\r\n"
        ));
    });
    let mut caller = Asked::default();
    let address = server.at("/5");
    let request = Request {
        address: &address,
        ..Request::default()
    };
    let result = fetch_with(&settings(), &request, &Stop::new(), &mut caller);
    assert_eq!(result.unwrap_err(), Error::TooManyRedirects);
    assert!(caller.leaving.is_empty(), "{:?}", caller.leaving);
}

/// A kept value has a limit too, or it could make a request that no server takes.
#[test]
fn a_kept_value_that_is_too_long_is_not_sent() {
    assert!(fits_header(&"x".repeat(4096)));
    assert!(!fits_header(&"x".repeat(4097)));
}

/// What stands around the page is counted as well: trailers, the lines before chunks, and heads before the real one.
#[cfg(target_os = "linux")]
#[test]
fn what_stands_around_a_page_has_limits() {
    let chunked = "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n";
    let long = "x".repeat(100);
    for (answer, error) in [
        (
            format!("{chunked}0\r\n{}\r\n", format!("A: {long}\r\n").repeat(50)),
            Error::HeadersTooLarge,
        ),
        (
            format!("{chunked}1;{}\r\nx\r\n0\r\n\r\n", long.repeat(3)),
            Error::BadAnswer("a broken chunk"),
        ),
        (
            format!("HTTP/1.1 103 Early\r\nA: {long}\r\n\r\n").repeat(50),
            Error::HeadersTooLarge,
        ),
    ] {
        let server = Server::plain(move |_, peer| peer.say(&answer));
        assert_eq!(get(&server.at("/")).unwrap_err(), error);
    }
}

/// Closing the tab must not wait for the server: neither for its encryption, nor its answer, nor the rest of a page.
#[test]
fn a_stop_from_another_thread_ends_it_at_once() {
    let server = Server::plain(|request, peer| {
        if request.starts_with("GET /half ") {
            peer.say("HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\nhello");
        }
        peer.wait();
    });
    let (_listener, mute) = mute();
    for address in [server.at("/nothing"), server.at("/half"), mute] {
        let stop = Stop::new();
        let there = stop.clone();
        let stopper = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(500));
            there.stop();
            Instant::now()
        });
        let request = Request {
            address: &address,
            ..Request::default()
        };
        let result = fetch_with(&settings(), &request, &stop, &mut ());
        let end = Instant::now();
        let stopped = stopper.join().unwrap();
        assert_eq!(result.unwrap_err(), Error::Stopped, "{address}");
        assert!(
            end.saturating_duration_since(stopped) < Duration::from_secs(2),
            "{address}"
        );
        assert!(
            stop.lock().hooks.is_empty(),
            "nothing of an ended fetch stays in the stop"
        );
    }
}

/// A stop can come before the fetch has begun, and then nothing may go out.
#[test]
fn a_stop_before_the_start_asks_nobody() {
    let server = Server::plain(|_, peer| peer.say("HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n"));
    let stop = Stop::new();
    stop.stop();
    let address = server.at("/");
    let request = Request {
        address: &address,
        ..Request::default()
    };
    assert_eq!(
        fetch_with(&settings(), &request, &stop, &mut ()).unwrap_err(),
        Error::Stopped
    );
    assert!(server.seen().is_empty());
}

/// One DER value.
fn der(tag: u8, parts: &[&[u8]]) -> Vec<u8> {
    let content = parts.concat();
    let mut value = vec![tag];
    match content.len() {
        length @ 0..=127 => value.push(length as u8),
        length @ 128..=255 => value.extend([0x81, length as u8]),
        length => value.extend([0x82, (length >> 8) as u8, length as u8]),
    }
    value.extend(content);
    value
}

struct Signer {
    name: Vec<u8>,
    key: EcdsaKeyPair,
    pkcs8: Vec<u8>,
}

impl Signer {
    fn new(name: &str) -> Signer {
        let random = SystemRandom::new();
        let pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &random).unwrap();
        let key =
            EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, pkcs8.as_ref(), &random)
                .unwrap();
        let common = der(0x30, &[&[6, 3, 0x55, 4, 3], &der(0x0c, &[name.as_bytes()])]);
        Signer {
            name: der(0x30, &[&der(0x31, &[&common])]),
            key,
            pkcs8: pkcs8.as_ref().to_vec(),
        }
    }

    /// A certificate for `subject` until the year `until`, with one extension.
    fn sign(&self, subject: &Signer, until: &str, extension: &[u8]) -> CertificateDer<'static> {
        const ECDSA_SHA256: &[u8] = &[0x30, 10, 6, 8, 0x2a, 0x86, 0x48, 0xce, 0x3d, 4, 3, 2];
        const P256: &[u8] = &[
            0x30, 19, 6, 7, 0x2a, 0x86, 0x48, 0xce, 0x3d, 2, 1, 6, 8, 0x2a, 0x86, 0x48, 0xce, 0x3d,
            3, 1, 7,
        ];
        let time = der(
            0x30,
            &[
                &der(0x17, &[b"200101000000Z"]),
                &der(0x17, &[until.as_bytes(), b"0101000000Z"]),
            ],
        );
        let public = der(
            0x30,
            &[P256, &der(3, &[&[0], subject.key.public_key().as_ref()])],
        );
        let extensions = der(0xa3, &[&der(0x30, &[extension])]);
        let body = der(
            0x30,
            &[
                &[0xa0, 3, 2, 1, 2],
                &[2, 1, 1],
                ECDSA_SHA256,
                &self.name,
                &time,
                &subject.name,
                &public,
                &extensions,
            ],
        );
        let signature = self.key.sign(&SystemRandom::new(), &body).unwrap();
        der(
            0x30,
            &[&body, ECDSA_SHA256, &der(3, &[&[0], signature.as_ref()])],
        )
        .into()
    }
}

/// An authority of the test's own, and a server that shows a certificate from it for `ip`.
fn secure_server(ip: [u8; 4], until: &str) -> (Server, CertificateDer<'static>) {
    let authority = Signer::new("Test authority");
    let is_authority = der(
        0x30,
        &[
            &[6, 3, 0x55, 0x1d, 0x13],
            &[1, 1, 0xff],
            &der(4, &[&[0x30, 3, 1, 1, 0xff]]),
        ],
    );
    let root = authority.sign(&authority, "49", &is_authority);
    let leaf = Signer::new("Test server");
    let names = der(
        0x30,
        &[
            &[6, 3, 0x55, 0x1d, 0x11],
            &der(4, &[&der(0x30, &[&der(0x87, &[&ip])])]),
        ],
    );
    let certificate = authority.sign(&leaf, until, &names);
    // Said to be old for its lack of post-quantum algorithms; the other one, aws-lc, is not allowed here.
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(
            vec![certificate, root.clone()],
            PrivatePkcs8KeyDer::from(leaf.pkcs8.clone()).into(),
        )
        .unwrap();
    let server = Server::start(Some(Arc::new(config)), |request, peer| {
        peer.say(match request.starts_with("GET / ") {
            true => "HTTP/1.1 200 OK\r\nContent-Length: 6\r\n\r\nsecret",
            // only the end of the connection ends the page
            false => "HTTP/1.1 200 OK\r\n\r\nsecret",
        });
    });
    (server, root)
}

/// The way that every program takes: whoever is on the line with a certificate of his own gets no request at all.
#[test]
fn a_certificate_that_the_system_does_not_trust_is_refused() {
    for (ip, until) in [
        ([127, 0, 0, 1], "49"),
        ([127, 0, 0, 1], "21"),
        ([127, 0, 0, 2], "49"),
    ] {
        let (server, _) = secure_server(ip, until);
        let address = format!("https://127.0.0.1:{}/", server.port);
        let error = fetch(
            &Request {
                address: &address,
                ..Request::default()
            },
            &Stop::new(),
            &mut (),
        )
        .unwrap_err();
        assert!(
            matches!(error, Error::Certificate(_)),
            "{ip:?} until {until}: {error:?}"
        );
        assert!(server.seen().is_empty(), "the server saw a request");
    }
}

/// Without a length only the end of the connection ends a page, and anybody on the line can cut a connection. TLS says
/// goodbye at a real end.
#[cfg(target_os = "linux")]
#[test]
fn a_page_without_a_length_needs_a_proper_end() {
    let (server, root) = secure_server([127, 0, 0, 1], "49");
    let mut roots = rustls::RootCertStore::empty();
    roots.add(root).unwrap();
    let mut settings = settings();
    settings.roots = Some(roots);
    let at = |path| format!("https://127.0.0.1:{}{path}", server.port);
    assert_eq!(get_with(&settings, &at("/open")).unwrap().bytes, b"secret");
    assert_eq!(get_with(&settings, &at("/cut")).unwrap_err(), Error::CutOff);
}

/// With an authority that counts as trusted: the page comes, and time and name are still looked at.
#[cfg(target_os = "linux")]
#[test]
fn a_trusted_certificate_still_needs_its_time_and_name() {
    for (ip, until, result) in [
        ([127, 0, 0, 1], "49", Ok(b"secret".to_vec())),
        (
            [127, 0, 0, 1],
            "21",
            Err(Error::Certificate(Certificate::Expired)),
        ),
        (
            [127, 0, 0, 2],
            "49",
            Err(Error::Certificate(Certificate::OtherName)),
        ),
    ] {
        let (server, root) = secure_server(ip, until);
        let mut roots = rustls::RootCertStore::empty();
        roots.add(root).unwrap();
        let mut settings = settings();
        settings.roots = Some(roots);
        let got = get_with(&settings, &format!("https://127.0.0.1:{}/", server.port));
        assert_eq!(got.map(|page| page.bytes), result, "{ip:?} until {until}");
    }
}
