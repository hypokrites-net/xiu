//! Whole sessions against made-up servers on 127.0.0.1, with the threads of a real tab. The addresses of a name are made
//! up too: nothing here asks a resolver or leaves this computer.
use super::protocol::{
    BINARY, DO, ECHO, GO_AHEAD, SB, SE, TERMINAL_TYPE, TIMING_MARK, WILL, WINDOW_SIZE, WONT,
};
use super::*;
use crate::tab::UserEvent;
use crate::tab::io::{CloseAction, CloseTarget};
use crate::tab::tests::{settings, wake_channel};
use std::net::{Ipv4Addr, TcpListener};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::Instant;
use xiu_core::menu::Action;
use xiu_core::telnet::Enter;
use xiu_term::ViewerAction;
use xiu_term::input::Mods;

const SIZE: Size = Size::cells(80, 24);
const LIMIT: Duration = Duration::from_secs(10);

/// What becomes of an attempt at one address.
#[derive(Clone)]
enum Way {
    To(SocketAddr),
    Fails(ErrorKind),
    /// Until the test lets it go.
    Hangs(Arc<Mutex<Receiver<()>>>),
}

/// The addresses of the one name that there is.
#[derive(Clone)]
struct Made {
    ways: Vec<Way>,
    tried: Arc<Mutex<Vec<usize>>>,
}

impl Made {
    fn new(ways: Vec<Way>) -> Self {
        Self {
            ways,
            tried: Arc::default(),
        }
    }
}

impl Net for Made {
    fn find(&self, host: &str, port: u16) -> io::Result<Vec<SocketAddr>> {
        assert_eq!((host, port), ("box.test", 2323));
        let at = |i| SocketAddr::new(Ipv4Addr::new(192, 0, 2, i).into(), port);
        Ok((0..self.ways.len() as u8).map(at).collect())
    }

    fn connect(&self, address: &SocketAddr) -> io::Result<TcpStream> {
        let SocketAddr::V4(v4) = address else {
            panic!("a made-up address")
        };
        let at = usize::from(v4.ip().octets()[3]);
        self.tried.lock().unwrap().push(at);
        match &self.ways[at] {
            Way::To(server) => TcpStream::connect(server),
            Way::Fails(kind) => Err((*kind).into()),
            Way::Hangs(go) => {
                let _ = go.lock().unwrap().recv();
                Err(ErrorKind::TimedOut.into())
            }
        }
    }
}

fn hanging() -> (Sender<()>, Way) {
    let (go, wait) = mpsc::channel();
    (go, Way::Hangs(Arc::new(Mutex::new(wait))))
}

struct Server(TcpListener);

impl Server {
    fn new() -> Self {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        listener.set_nonblocking(true).unwrap();
        Self(listener)
    }

    fn way(&self) -> Way {
        Way::To(self.0.local_addr().unwrap())
    }

    fn accept(&self) -> TcpStream {
        let end = Instant::now() + LIMIT;
        loop {
            match self.0.accept() {
                Ok((stream, _)) => {
                    stream.set_nonblocking(false).unwrap();
                    stream.set_read_timeout(Some(LIMIT)).unwrap();
                    return stream;
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock && Instant::now() < end => {
                    std::thread::sleep(Duration::from_millis(1));
                }
                Err(e) => panic!("nobody connected: {e}"),
            }
        }
    }
}

/// The next bytes that the server gets are these.
#[track_caller]
fn gets(server: &mut TcpStream, expected: &[u8]) {
    let mut got = vec![0; expected.len()];
    server.read_exact(&mut got).unwrap();
    assert_eq!(got, expected);
}

struct Rig {
    tab: Tab,
    wakes: Receiver<UserEvent>,
    viewer: Vec<ViewerAction>,
}

impl Rig {
    fn open(net: &Made, args: &[&str]) -> Self {
        let args: Vec<String> = args.iter().map(|&arg| arg.into()).collect();
        let starter = TelnetStarter(net.clone());
        let (waker, wakes) = wake_channel();
        let tab = Tab::start(
            1,
            SIZE,
            Program::telnet(&starter, &args, "box.test", 2323),
            waker,
            Instant::now(),
            &mut crate::keyboard::Keyboard::default(),
            settings(None),
        )
        .unwrap();
        Self {
            tab,
            wakes,
            viewer: Vec::new(),
        }
    }

    /// One that is connected to a server, and that server.
    fn connected(args: &[&str]) -> (Self, TcpStream) {
        let server = Server::new();
        let mut x = Self::open(&Made::new(vec![server.way()]), args);
        let stream = server.accept();
        x.until("connected", |x| x.state() == "connected");
        (x, stream)
    }

    fn again(&mut self, net: &Made, args: &[&str]) {
        let args: Vec<String> = args.iter().map(|&arg| arg.into()).collect();
        let starter = TelnetStarter(net.clone());
        let (waker, wakes) = wake_channel();
        let program = Program::telnet(&starter, &args, "box.test", 2323);
        self.tab.restart(SIZE, program, waker).unwrap();
        self.wakes = wakes;
    }

    fn step(&mut self) {
        while self.wakes.try_recv().is_ok() {}
        self.viewer.extend(self.tab.take_wake(0).viewer);
        self.tab.poll_io(0, true);
    }

    #[track_caller]
    fn until(&mut self, what: &str, mut ready: impl FnMut(&mut Self) -> bool) {
        let end = Instant::now() + LIMIT;
        loop {
            self.step();
            if ready(self) {
                return;
            }
            assert!(Instant::now() < end, "{what}:\n{}", self.text());
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    #[track_caller]
    fn shows(&mut self, text: &str) {
        self.until(text, |x| x.text().contains(text));
    }

    /// All of it, with what has gone out of sight above.
    fn text(&self) -> String {
        self.tab.state.with(|s| {
            let mut lines = s.term.scrollback_lines();
            lines.extend(s.term.screen_lines());
            lines.join("\n").trim_end().to_owned()
        })
    }

    fn state(&self) -> &'static str {
        self.tab.telnet_status().unwrap()
    }

    fn types(&mut self, bytes: &[u8]) {
        self.tab.write_key(0, bytes);
    }

    fn key(&mut self, code: &str, logical: &str, ctrl: bool) {
        self.tab.program_key(
            0,
            &RawKey {
                code,
                logical,
                pressed: true,
                mods: Mods { ctrl, ..Mods::NONE },
                ..Default::default()
            },
        );
    }

    #[track_caller]
    fn ends(&mut self, state: &str, line: &str) {
        self.until(state, |x| x.tab.ended());
        assert_eq!(self.state(), state);
        assert!(!self.tab.accepts_input());
        let text = self.text();
        let last = text.lines().last().unwrap();
        assert!(last.starts_with(&format!("{line} at ")), "{text}");
        assert!(last.contains("Enter: connect again"), "{text}");
    }

    fn link(&self) -> Arc<Link> {
        self.tab.telnet.clone().unwrap()
    }
}

/// A tab with a connection for the tests of the window, and its server.
pub(crate) fn connected() -> (Tab, TcpStream) {
    let (x, server) = Rig::connected(&[]);
    (x.tab, server)
}

/// The threads of a session are gone when nobody has its link but the test.
#[track_caller]
fn alone(link: Arc<Link>) {
    let end = Instant::now() + LIMIT;
    while Arc::strong_count(&link) > 1 {
        assert!(Instant::now() < end, "a thread of the session goes on");
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn a_login_is_a_terminal_like_any_other_and_nothing_is_sent_that_was_not_asked_for() {
    let (mut x, mut server) = Rig::connected(&[]);
    x.shows("Connected");
    let text = x.text();
    assert_eq!(text.matches("Telnet is not secret").count(), 1);
    assert!(text.contains("passwords too, can be read on the way"));
    assert!(text.contains("Connecting to box.test port 2323"));
    // The very first byte on the way is that key.
    x.types(b"x");
    gets(&mut server, b"x");
    x.shows("Connected\nx");

    server
        .write_all(&[
            IAC,
            DO,
            TERMINAL_TYPE,
            IAC,
            DO,
            WINDOW_SIZE,
            IAC,
            WILL,
            ECHO,
            IAC,
            DO,
            39,
        ])
        .unwrap();
    gets(&mut server, &[IAC, WILL, TERMINAL_TYPE]);
    gets(&mut server, &[IAC, WILL, WINDOW_SIZE]);
    gets(&mut server, &[IAC, SB, WINDOW_SIZE, 0, 80, 0, 24, IAC, SE]);
    gets(&mut server, &[IAC, DO, ECHO, IAC, WONT, 39]);
    server
        .write_all(&[IAC, SB, TERMINAL_TYPE, 1, IAC, SE])
        .unwrap();
    gets(&mut server, &[IAC, SB, TERMINAL_TYPE, 0]);
    gets(&mut server, b"XTERM-256COLOR");
    gets(&mut server, &[IAC, SE]);
    server.write_all(b"\r\n\x1b[1mbox\x1b[0m login: ").unwrap();
    x.shows("box login:");
    // The server shows what it wants to: a password is not seen here.
    x.types(b"geheim");
    x.types(b"\r");
    gets(&mut server, b"geheim\r\n");
    server.write_all("\r\nwelcome, ada ✓".as_bytes()).unwrap();
    x.shows("welcome, ada ✓");
    assert!(!x.text().contains("geheim"));

    // The window has another size, and so has the terminal there.
    x.tab.resize(0, Size::cells(100, 30));
    x.until("the size", |x| x.tab.poll_io(1000, true) || true);
    gets(&mut server, &[IAC, SB, WINDOW_SIZE, 0, 100, 0, 30, IAC, SE]);
    // What the terminal is asked it answers, with 255 doubled as any other byte of the text.
    server.write_all(b"\x1b[6n").unwrap();
    let mut answer = [0; 2];
    server.read_exact(&mut answer).unwrap();
    assert_eq!(&answer, b"\x1b[");
}

#[test]
fn a_server_that_only_sends_text_works_and_what_is_typed_is_seen() {
    let (mut x, mut server) = Rig::connected(&[]);
    server.write_all(b"220 mail ready\n250 fine\n").unwrap();
    x.shows("220 mail ready\n250 fine");
    x.types(b"HELOO");
    x.types(b"\x7f");
    x.types(b" me");
    x.types(b"\r");
    gets(&mut server, b"HELOO\x7f me\r\n");
    server.write_all(b"250 hello\n").unwrap();
    x.shows("HELO me\n250 hello");
    // A paste is seen too, and each of its lines ends as the server wants it.
    x.tab.paste(0, "one\r\ntwo");
    x.tab.answer_widget(0, Action::Paste);
    gets(&mut server, b"one\r\ntwo");
    x.shows("one\ntwo");
    // A key that has no letter shows nothing.
    x.types(b"\x1b[A");
    x.types(b"!");
    gets(&mut server, b"\x1b[A!");
    x.shows("two!");
    x.key("KeyC", "c", true);
    gets(&mut server, b"\x03");
    x.shows("two!^C");
}

#[test]
fn the_choices_of_a_profile_hold_and_the_menu_changes_them_while_it_runs() {
    let (mut x, mut server) = Rig::connected(&["--enter", "lf", "--echo", "off"]);
    x.types(b"a\r");
    gets(&mut server, b"a\n");
    x.tab.telnet_ask(0, Ask::Enter(Enter::Cr));
    x.tab.telnet_ask(0, Ask::Echo(Echo::On));
    x.types(b"b\r");
    gets(&mut server, b"b\r\0");
    x.shows("Connected\nb");
    // Also when the server says that it shows it.
    server.write_all(&[IAC, WILL, ECHO]).unwrap();
    gets(&mut server, &[IAC, DO, ECHO]);
    x.types(b"twice");
    gets(&mut server, b"twice");
    x.shows("twice");
    let menu = x.tab.telnet_menu().unwrap();
    let chosen: Vec<_> = menu
        .children
        .iter()
        .flat_map(|item| &item.children)
        .filter(|item| item.glyph == Some('●'))
        .map(|item| item.label.as_str())
        .collect();
    assert_eq!(chosen, ["CR", "Always", "utf-8"]);
}

#[cfg(feature = "page")]
#[test]
fn an_older_set_of_letters_is_read_and_written_and_can_be_changed() {
    let (mut x, mut server) = Rig::connected(&["--text", "koi8-r"]);
    server.write_all(b"\xf0\xd2\xc9\xd7\xc5\xd4 ").unwrap();
    x.shows("Привет");
    x.types("да".as_bytes());
    gets(&mut server, b"\xc4\xc1");
    x.shows("Привет да");
    // Its Ъ is the byte that the protocol doubles, on both ways.
    x.types("Ъ".as_bytes());
    gets(&mut server, &[IAC, IAC]);
    server.write_all(&[IAC, IAC, b'.']).unwrap();
    x.shows("Ъ.");
    x.tab.telnet_ask(0, Ask::Set("iso-8859-15"));
    server.write_all(b"\r\n\xa4 5").unwrap();
    x.shows("€ 5");
}

#[test]
fn break_and_are_you_there_go_to_the_server_from_the_menu() {
    let (mut x, mut server) = Rig::connected(&[]);
    x.tab.telnet_ask(0, Ask::Break);
    assert_eq!(x.tab.status(), Some("Break sent"));
    x.tab.telnet_ask(0, Ask::AreYouThere);
    gets(&mut server, &[IAC, BREAK, IAC, ARE_YOU_THERE]);
    drop(server);
    x.ends("ended", "connection ended");
    x.tab.telnet_ask(0, Ask::Break);
    assert_eq!(
        x.tab.status(),
        Some("Not sent: the server takes nothing now")
    );
}

#[test]
fn every_address_of_a_name_is_tried_in_turn() {
    let server = Server::new();
    let net = Made::new(vec![
        Way::Fails(ErrorKind::TimedOut),
        Way::Fails(ErrorKind::ConnectionRefused),
        server.way(),
        Way::Fails(ErrorKind::ConnectionRefused),
    ]);
    let mut x = Rig::open(&net, &[]);
    let _stream = server.accept();
    x.shows("Connected");
    assert_eq!(*net.tried.lock().unwrap(), [0, 1, 2]);
    for address in ["Trying 192.0.2.0", "Trying 192.0.2.1", "Trying 192.0.2.2"] {
        assert!(x.text().contains(address), "{}", x.text());
    }
    // Not without an end, however many a name has.
    let net = Made::new(vec![Way::Fails(ErrorKind::ConnectionRefused); 40]);
    Rig::open(&net, &[]).ends("refused", "connection refused");
    assert_eq!(net.tried.lock().unwrap().len(), ADDRESSES);
}

#[test]
fn the_tab_says_why_there_is_no_connection() {
    use ErrorKind::{ConnectionRefused, NetworkUnreachable, TimedOut};
    for (kinds, state, line) in [
        (&[][..], "name not found", "name not found"),
        (&[ConnectionRefused], "refused", "connection refused"),
        (&[TimedOut], "no answer", "no answer"),
        (&[NetworkUnreachable], "not reached", "computer not reached"),
        // A refusal says that the computer is there.
        (
            &[ConnectionRefused, TimedOut],
            "refused",
            "connection refused",
        ),
        (&[NetworkUnreachable, TimedOut], "no answer", "no answer"),
    ] {
        let ways = kinds.iter().map(|&kind| Way::Fails(kind)).collect();
        let mut x = Rig::open(&Made::new(ways), &[]);
        x.ends(state, line);
        assert_eq!(x.tab.request_close(0, CloseTarget::Tab), {
            CloseAction::Finish(CloseTarget::Tab)
        });
    }
}

#[test]
fn an_attempt_to_connect_can_be_stopped() {
    type Stop = fn(&mut Rig);
    let stops: [(&str, Stop); 4] = [
        ("Ctrl+C", |x| x.key("KeyC", "c", true)),
        ("Escape", |x| x.key("Escape", "Escape", false)),
        ("the command", |x| x.tab.interrupt(0)),
        ("the menu", |x| x.tab.telnet_ask(0, Ask::HangUp)),
    ];
    for (name, stop) in stops {
        let (go, hangs) = hanging();
        let server = Server::new();
        let net = Made::new(vec![hangs, server.way()]);
        let mut x = Rig::open(&net, &[]);
        x.shows("Trying 192.0.2.0");
        assert_eq!(x.state(), "connecting", "{name}");
        // What is typed now is for nobody, and is not kept for the server.
        x.types(b"secret");
        x.key("KeyA", "a", false);
        x.tab.paste(0, "secret");
        assert_eq!(x.state(), "connecting", "{name}");
        stop(&mut x);
        x.ends("stopped", "connection stopped");
        // The rest of the attempt finds out, and tries no other address.
        let link = x.link();
        drop(x);
        drop(go);
        alone(link);
        assert_eq!(*net.tried.lock().unwrap(), [0], "{name}");
        assert!(server.0.accept().is_err(), "{name}");
    }
}

#[test]
fn a_tab_that_connects_closes_without_a_question_and_a_connected_one_asks() {
    let (_go, hangs) = hanging();
    let mut x = Rig::open(&Made::new(vec![hangs]), &[]);
    x.shows("Connecting");
    assert_eq!(x.tab.request_close(0, CloseTarget::Tab), CloseAction::Wait);
    assert!(x.tab.widget.is_none());
    x.until("closed", |x| x.tab.ended());

    let (mut x, mut server) = Rig::connected(&[]);
    x.tab.request_close(0, CloseTarget::Tab);
    let question = x.tab.widget.as_ref().unwrap().title_lines.join(" ");
    assert!(question.contains("Telnet"), "{question}");
    x.tab.answer_widget(0, Action::Cancel);
    x.types(b"on");
    gets(&mut server, b"on");
    x.tab.request_close(0, CloseTarget::Tab);
    x.tab.answer_widget(0, Action::CloseNow);
    x.until("closed", |x| x.tab.ended());
    assert_eq!(server.read(&mut [0; 8]).unwrap_or(0), 0, "it hangs up");
    let link = x.link();
    drop(x);
    alone(link);
}

#[test]
fn enter_connects_again_with_what_was_chosen_and_warns_no_second_time() {
    let (mut x, mut first) = Rig::connected(&["--enter", "lf"]);
    x.tab.telnet_ask(0, Ask::Enter(Enter::Cr));
    x.tab.telnet_ask(0, Ask::Echo(Echo::Off));
    first.write_all(&[IAC, DO, BINARY]).unwrap();
    gets(&mut first, &[IAC, WILL, BINARY]);
    // All that it said before the end is shown, however late it is read.
    let long = "line\r\n".repeat(3000) + "goodbye";
    first.write_all(long.as_bytes()).unwrap();
    drop(first);
    x.ends("ended", "connection ended");
    assert!(x.text().contains("goodbye"));

    let server = Server::new();
    x.again(&Made::new(vec![server.way()]), &["--enter", "lf"]);
    let mut second = server.accept();
    x.until("connected", |x| x.state() == "connected");
    x.types(b"z\r");
    // The new server has agreed to nothing yet.
    gets(&mut second, b"z\r\0");
    second.write_all(b"again").unwrap();
    x.shows("again");
    let text = x.text();
    assert_eq!(text.matches("Telnet is not secret").count(), 1, "{text}");
    assert!(!text.contains("zagain"), "nothing is shown twice");
}

#[test]
fn a_flood_is_taken_in_parts_and_the_tab_goes_on() {
    let (mut x, mut server) = Rig::connected(&[]);
    let link = x.link();
    // The terminal does not read: the screen is held.
    let (more, less) = {
        let state = x.tab.state.clone();
        let mut out = server.try_clone().unwrap();
        out.set_write_timeout(Some(Duration::from_millis(300)))
            .unwrap();
        state.with(|_| {
            let part = vec![b'y'; 1 << 20];
            let mut sent = 0;
            while let Ok(n) = out.write(&part) {
                sent += n;
                if sent > 256 << 20 {
                    break;
                }
            }
            let state = link.lock();
            (sent, state.incoming.len())
        })
    };
    assert!(more < 256 << 20, "the server has to wait");
    // One read more than the limit, and at the most three bytes for each.
    assert!(less <= INCOMING + 3 * PART, "{less} bytes wait");
    // Endless talk about options, with a server that reads no answer, and then it is a terminal again.
    let talk = [IAC, DO, TIMING_MARK, IAC, WILL, 200, IAC, DO, GO_AHEAD].repeat(20_000);
    server.set_write_timeout(Some(LIMIT)).unwrap();
    server.write_all(&talk).unwrap();
    server.write_all(b"\r\nstill here\r\n").unwrap();
    x.shows("still here");
    assert!(link.lock().outgoing.capacity() <= 2 * (OUTGOING + ANSWERS));
}

#[test]
fn a_server_that_never_reads_holds_nobody_up() {
    let (mut x, server) = Rig::connected(&[]);
    x.tab.telnet_ask(0, Ask::Echo(Echo::On));
    let text = "z".repeat(1 << 20);
    // Until the socket, the link and the tab's own queue are full.
    x.until("full", |x| {
        if x.tab.status() != Some("paste waiting for room · Ctrl+C cancels") {
            x.tab.paste(0, &text);
        }
        x.link().lock().outgoing.len() > OUTGOING - 64
            && x.tab.status() == Some("paste waiting for room · Ctrl+C cancels")
    });
    let link = x.link();
    {
        let state = link.lock();
        assert!(state.outgoing.len() <= OUTGOING + ANSWERS);
        assert!(state.own.len() <= OWN + (1 << 20));
    }
    // Break finds a place, until there is none.
    while link.ask(Ask::Break) {
        assert!(link.lock().outgoing.len() <= OUTGOING + ANSWERS);
    }
    x.tab.request_close(0, CloseTarget::Tab);
    x.tab.answer_widget(0, Action::CloseNow);
    x.until("closed", |x| x.tab.ended());
    drop(x);
    alone(link);
    drop(server);
}

#[test]
fn what_xiu_shows_itself_has_a_limit_while_the_terminal_does_not_read() {
    let net = Arc::new(Made::new(Vec::new()));
    let link = Link::new("box.test", 2323, SIZE, Choices::default(), net);
    link.lock().phase = Phase::Connected;
    for _ in 0..1000 {
        link.echo(&[b'x'; 1024]);
    }
    assert!((OWN..OWN + 2048).contains(&link.lock().own.len()));
}

#[test]
fn what_a_program_elsewhere_names_is_not_opened_here() {
    let (mut x, mut server) = Rig::connected(&[]);
    server
        .write_all(b"\x1b]7;file:///etc\x07\x1b]8;;file:///etc/passwd\x07click\x1b]8;;\x07\r\ndone")
        .unwrap();
    x.shows("done");
    let at = x.text().lines().position(|line| line == "click").unwrap();
    x.tab.state.with(|s| {
        s.term.request_open_link(at, 0);
    });
    x.step();
    assert!(x.viewer.is_empty(), "{:?}", x.viewer);
    assert!(x.tab.viewer.desktop_folder.is_none());
}

#[test]
fn a_write_that_fails_does_not_end_what_is_still_to_be_read() {
    let server = Server::new();
    let Way::To(address) = server.way() else {
        unreachable!()
    };
    let stream = TcpStream::connect(address).unwrap();
    stream.shutdown(Shutdown::Write).unwrap();
    let net = Arc::new(Made::new(Vec::new()));
    let link = Link::new("box.test", 2323, SIZE, Choices::default(), net);
    link.lock().phase = Phase::Connected;
    link.lock().outgoing = b"typed".to_vec();
    link.transmit(&stream);
    assert_eq!(link.phase(), Phase::Connected);
    assert!(link.take(b"the last words"));
}

#[test]
fn each_line_of_a_marked_paste_ends_as_was_chosen() {
    let (mut x, mut server) = Rig::connected(&["--enter", "cr"]);
    server.write_all(b"\x1b[?2004hready").unwrap();
    x.shows("ready");
    x.tab.paste(0, "a\nb\r\nc");
    gets(&mut server, b"\x1b[200~a\r\0b\r\0c\x1b[201~");
}

#[cfg(not(feature = "page"))]
#[test]
fn a_set_that_this_xiu_has_not_is_refused() {
    let net = Made::new(Vec::new());
    let words = ["box.test", "2323", "--text", "koi8-r"].map(String::from);
    let starter = TelnetStarter(net);
    assert!(starter.start(None, SIZE, "", &words).is_err());
}

#[test]
fn urgent_data_stays_at_its_place() {
    let (mut x, server) = Rig::connected(&[]);
    let mut out = server.try_clone().unwrap();
    // As a server stops its output: the last byte of IAC DM is the urgent one. It is `!` here.
    out.write_all(b"be").unwrap();
    urgent(&server, b"fore!");
    out.write_all(b"after").unwrap();
    x.shows("before!after");
}

fn urgent(stream: &TcpStream, bytes: &[u8]) {
    #[cfg(unix)]
    // SAFETY: the descriptor is open and the bytes live during the call.
    let sent = unsafe {
        use std::os::fd::AsRawFd;
        libc::send(
            stream.as_raw_fd(),
            bytes.as_ptr().cast(),
            bytes.len(),
            libc::MSG_OOB,
        )
    };
    #[cfg(windows)]
    // SAFETY: the socket is open and the bytes live during the call.
    let sent = unsafe {
        use std::os::windows::io::AsRawSocket;
        use windows_sys::Win32::Networking::WinSock::{MSG_OOB, send};
        send(
            stream.as_raw_socket() as usize,
            bytes.as_ptr(),
            bytes.len() as i32,
            MSG_OOB,
        )
    };
    assert_eq!(sent as usize, bytes.len());
}

#[test]
fn what_is_typed_is_shown_as_a_terminal_would() {
    for (typed, seen) in [
        (&b"ab"[..], "ab"),
        (b"\r", "\r\n"),
        (b"a\r\nb\nc", "a\r\nb\r\nc"),
        (b"\x7f\x08", "\u{8} \u{8}\u{8} \u{8}"),
        (b"\t\x03\x1b", "\t^C^["),
        (b"\x1b[A", ""),
        (b"\x1bOP", ""),
        ("é\u{85}".as_bytes(), "é"),
    ] {
        assert_eq!(shown(typed), seen, "{typed:?}");
    }
}

#[test]
fn a_start_with_wrong_words_is_refused_and_connects_nowhere() {
    let net = Made::new(vec![Way::Fails(ErrorKind::ConnectionRefused)]);
    let starter = TelnetStarter(net.clone());
    for words in [
        &[][..],
        &["box.test"],
        &["box.test", "x"],
        &["box.test", "2323", "--echo"],
        &["box.test", "2323", "-l", "ada"],
    ] {
        let words: Vec<String> = words.iter().map(|&word| word.into()).collect();
        assert!(starter.start(None, SIZE, "", &words).is_err(), "{words:?}");
    }
    assert!(net.tried.lock().unwrap().is_empty());
}

/// Quitting gives a connected tab the same time after Ctrl+C as one with SSH. One that has ended is not waited for.
#[test]
fn the_end_of_the_window_waits_for_a_connected_tab_alone() {
    use xiu_pty::close::Runs;
    let mut h = crate::tab::tests::Harness::new(xiu_pty::lifecycle::Kind::Conpty);
    let net = Arc::new(Made::new(Vec::new()));
    let link = Link::new("box.test", 2323, SIZE, Choices::default(), net);
    h.tab.telnet = Some(link.clone());
    let started = h.tab.started();
    link.lock().phase = Phase::Connected;
    assert_eq!(
        started.still_runs(&h.tab.session),
        Runs::Opaque(TELNET.into())
    );
    link.lock().phase = Phase::Connecting;
    assert_eq!(started.still_runs(&h.tab.session), Runs::Idle);
}
