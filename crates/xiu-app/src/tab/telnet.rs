//! A `telnet://` session. Xiu speaks the protocol itself and starts no program: a [`Link`] stands where the pty of
//! another tab stands, so the terminal, its limits and its close are those of every tab.
//!
//! Two threads have the socket and nothing else has: one finds the server and reads, one writes. They are never waited
//! for. What they share with the tab has a limit on each way, and a server that does not read or does not stop
//! stands before that limit, not the window. Nothing is sent before the server has answered the connection, and no
//! name and no password by itself. Nothing here logs what comes or goes.

mod protocol;
mod sets;

use super::start::{StartError, Started};
use super::{HostKind, Program, Starter, Tab};
use protocol::{ARE_YOU_THERE, BREAK, IAC, Protocol};
use sets::{Reading, Writing};
use std::io::{self, ErrorKind, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use xiu_core::menu::MenuItem;
use xiu_core::telnet::{Ask, Choices, Echo, Stage, menu_item};
use xiu_pty::lifecycle::Kind;
use xiu_pty::{Ended, Proc, Pty, Size, Spawned};
use xiu_term::key_event::RawKey;

pub(super) const TELNET: &str = "Telnet";

/// So long an address has to answer.
const PATIENCE: Duration = Duration::from_secs(10);
/// So many addresses of one name are tried.
const ADDRESSES: usize = 16;
/// One read from the server.
const PART: usize = 16 * 1024;
/// While so much of it waits for the terminal, no more is read.
const INCOMING: usize = 64 * 1024;
/// While so much waits for the server, no more is taken from the tab.
const OUTGOING: usize = 16 * 1024;
/// Beyond that, room for answers and commands. An answer that does not fit is not given: that server does not read.
const ANSWERS: usize = 4 * 1024;
/// Of what Xiu itself writes into the terminal, the echo of a paste above all.
const OWN: usize = 256 * 1024;

const NOT_SECRET: &str = "Telnet is not secret: all of it, passwords too, can be read on the way.";

/// How far the connection is. The words are those of the tab.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Phase {
    Connecting,
    Connected,
    Refused,
    NoAnswer,
    Unreachable,
    NoName,
    Stopped,
    Ended,
    Lost,
}

impl Phase {
    fn state(self) -> &'static str {
        match self {
            Self::Connecting => "connecting",
            Self::Connected => "connected",
            Self::Refused => "refused",
            Self::NoAnswer => "no answer",
            Self::Unreachable => "not reached",
            Self::NoName => "name not found",
            Self::Stopped => "stopped",
            Self::Ended => "ended",
            Self::Lost => "lost",
        }
    }

    /// The last line of the session, before the time.
    fn line(self) -> &'static str {
        match self {
            Self::Refused => "connection refused",
            Self::NoAnswer => "no answer",
            Self::Unreachable => "computer not reached",
            Self::NoName => "name not found",
            Self::Stopped => "connection stopped",
            Self::Lost => "connection lost",
            Self::Connecting | Self::Connected | Self::Ended => "connection ended",
        }
    }
}

/// The way to the server. Tests have their own addresses, and those without an answer.
pub(crate) trait Net: Send + Sync {
    fn find(&self, host: &str, port: u16) -> io::Result<Vec<SocketAddr>>;
    fn connect(&self, address: &SocketAddr) -> io::Result<TcpStream>;
}

#[derive(Clone, Copy)]
pub(crate) struct System;

impl Net for System {
    fn find(&self, host: &str, port: u16) -> io::Result<Vec<SocketAddr>> {
        Ok((host, port).to_socket_addrs()?.collect())
    }

    fn connect(&self, address: &SocketAddr) -> io::Result<TcpStream> {
        TcpStream::connect_timeout(address, PATIENCE)
    }
}

pub(crate) struct TelnetStarter<N = System>(pub(crate) N);

impl<N: Net + Clone + 'static> Starter for TelnetStarter<N> {
    /// `args` are the host, the port, and what the profile chose. The resolver alone supplies the first two.
    fn start(
        &self,
        _: Option<u64>,
        size: Size,
        _: &str,
        args: &[String],
    ) -> Result<Started, StartError> {
        let wrong = || StartError::io(TELNET, ErrorKind::InvalidInput.into());
        let [host, port, chosen @ ..] = args else {
            return Err(wrong());
        };
        let port = port.parse().map_err(|_| wrong())?;
        // Not in another set than the chosen one, without a word about it.
        let choices = Choices::from_args(chosen)
            .filter(|choices| sets::offered().contains(&choices.set))
            .ok_or_else(wrong)?;
        let link = Link::new(host, port, size, choices, Arc::new(self.0.clone()));
        Ok(Started {
            spawned: Spawned::new(
                Box::new(Output(link.clone())),
                Box::new(Input(link.clone())),
                Arc::new(Line(link.clone())),
            ),
            profile: TELNET.into(),
            program: "telnet".into(),
            // A line that hangs up at once and has no console: as a pty of Linux, on every system.
            kind: Kind::Linux,
            telnet: Some(link),
        })
    }
}

impl<'a> Program<'a> {
    pub(crate) fn telnet(
        starter: &'a dyn Starter,
        options: &[String],
        host: &str,
        port: u16,
    ) -> Self {
        let mut args = vec![host.to_owned(), port.to_string()];
        args.extend_from_slice(options);
        Self {
            starter,
            host: HostKind::Telnet,
            named: None,
            args,
        }
    }
}

struct State {
    phase: Phase,
    /// The terminal asked for its first output, and the search for the server began.
    begun: bool,
    /// The tab has said that telnet is not secret.
    told: bool,
    choices: Choices,
    protocol: Protocol,
    reading: Reading,
    writing: Writing,
    /// What Xiu itself writes into the terminal.
    own: Vec<u8>,
    incoming: Vec<u8>,
    outgoing: Vec<u8>,
    /// To end the reads and the writes of the two threads, which have the same one.
    stream: Option<Arc<TcpStream>>,
}

impl State {
    fn over(&self) -> bool {
        !matches!(self.phase, Phase::Connecting | Phase::Connected)
    }

    fn say(&mut self, line: &str) {
        self.own
            .extend_from_slice(format!("\x1b[2;3m{line}\x1b[0m\r\n").as_bytes());
    }

    /// A whole command or answer. False without room for it.
    fn command(&mut self, bytes: &[u8]) -> bool {
        command(&mut self.outgoing, bytes)
    }
}

fn command(outgoing: &mut Vec<u8>, bytes: &[u8]) -> bool {
    let fits = outgoing.len() + bytes.len() <= OUTGOING + ANSWERS;
    if fits {
        outgoing.extend_from_slice(bytes);
    }
    fits
}

/// One session, from the search for the server to its end.
pub(crate) struct Link {
    host: String,
    port: u16,
    net: Arc<dyn Net>,
    state: Mutex<State>,
    changed: Condvar,
}

impl Link {
    fn new(host: &str, port: u16, size: Size, choices: Choices, net: Arc<dyn Net>) -> Arc<Self> {
        Arc::new(Self {
            host: host.into(),
            port,
            net,
            state: Mutex::new(State {
                phase: Phase::Connecting,
                begun: false,
                told: false,
                protocol: Protocol::new((size.cols, size.rows)),
                reading: Reading::of(choices.set),
                writing: Writing::of(choices.set),
                choices,
                own: Vec::new(),
                incoming: Vec::new(),
                outgoing: Vec::new(),
                stream: None,
            }),
            changed: Condvar::new(),
        })
    }

    /// A panic of one thread is the end of this session, not of the window that looks at it.
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn wait<'a>(&self, state: MutexGuard<'a, State>) -> MutexGuard<'a, State> {
        self.changed
            .wait(state)
            .unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn phase(&self) -> Phase {
        self.lock().phase
    }

    /// The same tab connects again: what was chosen in it stays, and what it said once it does not say again.
    pub(super) fn follows(&self, before: &Link) {
        let (choices, told) = {
            let before = before.lock();
            (before.choices, before.told)
        };
        let mut state = self.lock();
        state.told = told;
        state.choices = choices;
        state.reading = Reading::of(choices.set);
        state.writing = Writing::of(choices.set);
    }

    /// Nothing more comes or goes. The first reason stays.
    fn finish(&self, phase: Phase) {
        let mut state = self.lock();
        if state.over() {
            return;
        }
        state.phase = phase;
        state.outgoing = Vec::new();
        if let Some(stream) = state.stream.take() {
            hang_up(&stream);
        }
        self.changed.notify_all();
    }

    fn begin(self: &Arc<Self>, state: &mut State) {
        state.begun = true;
        if !state.told {
            state.told = true;
            state.say(NOT_SECRET);
        }
        let line = format!(
            "Connecting to {} port {} · Ctrl+C stops",
            self.host, self.port
        );
        state.say(&line);
        let link = self.clone();
        let search = std::thread::Builder::new().name("xiu-telnet".into());
        if search.spawn(move || link.run()).is_err() {
            state.phase = Phase::Unreachable;
            self.changed.notify_all();
        }
    }

    /// The thread that finds the server and reads from it.
    fn run(self: Arc<Self>) {
        /// However the thread ends, the session does too.
        struct End(Arc<Link>);
        impl Drop for End {
            fn drop(&mut self) {
                self.0.finish(Phase::Lost);
            }
        }
        let end = End(self);
        let link = &end.0;
        match link.search() {
            Ok(stream) => link.receive(stream),
            Err(phase) => link.finish(phase),
        }
    }

    /// One address after the other, until one takes the connection.
    fn search(&self) -> Result<TcpStream, Phase> {
        let mut addresses: Vec<SocketAddr> = Vec::new();
        for address in self.net.find(&self.host, self.port).unwrap_or_default() {
            if addresses.len() < ADDRESSES && !addresses.contains(&address) {
                addresses.push(address);
            }
        }
        let mut why = if addresses.is_empty() {
            Phase::NoName
        } else {
            Phase::Unreachable
        };
        for address in &addresses {
            {
                let mut state = self.lock();
                if state.over() {
                    return Err(Phase::Stopped);
                }
                if addresses.len() > 1 {
                    state.say(&format!("Trying {}", address.ip()));
                    self.changed.notify_all();
                }
            }
            match self.net.connect(address) {
                Ok(stream) => return Ok(stream),
                Err(e) => {
                    // Of several reasons the one that says most of the server.
                    why = match (e.kind(), why) {
                        (ErrorKind::ConnectionRefused, _) => Phase::Refused,
                        (ErrorKind::TimedOut | ErrorKind::WouldBlock, why)
                            if why != Phase::Refused =>
                        {
                            Phase::NoAnswer
                        }
                        (_, why) => why,
                    };
                }
            }
        }
        Err(why)
    }

    fn receive(self: &Arc<Self>, stream: TcpStream) {
        let _ = stream.set_nodelay(true);
        urgent_in_line(&stream);
        let stream = Arc::new(stream);
        {
            let mut state = self.lock();
            if state.over() {
                return;
            }
            state.stream = Some(stream.clone());
            state.phase = Phase::Connected;
            state.say("Connected");
            self.changed.notify_all();
        }
        let (link, out) = (self.clone(), stream.clone());
        let writer = std::thread::Builder::new().name("xiu-telnet-send".into());
        if writer.spawn(move || link.transmit(&out)).is_err() {
            return;
        }
        let mut part = vec![0; PART];
        loop {
            match (&*stream).read(&mut part) {
                Ok(0) => return self.finish(Phase::Ended),
                Ok(n) if self.take(&part[..n]) => {}
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                // Lost, or stopped here.
                Ok(_) | Err(_) => return,
            }
        }
    }

    /// Waits until the terminal has room for `bytes`. False once the session is over.
    fn take(&self, bytes: &[u8]) -> bool {
        let mut state = self.lock();
        while state.incoming.len() >= INCOMING && !state.over() {
            state = self.wait(state);
        }
        if state.over() {
            return false;
        }
        let State {
            protocol,
            reading,
            incoming,
            outgoing,
            ..
        } = &mut *state;
        let mut text = Vec::with_capacity(bytes.len());
        protocol.receive(bytes, &mut text, &mut |answer| {
            command(outgoing, answer);
        });
        reading.read(&text, incoming);
        self.changed.notify_all();
        true
    }

    /// The thread that writes to the server, and stands still while the server does not read.
    fn transmit(&self, mut stream: &TcpStream) {
        loop {
            let bytes = {
                let mut state = self.lock();
                while state.outgoing.is_empty() && !state.over() {
                    state = self.wait(state);
                }
                if state.over() {
                    return;
                }
                std::mem::take(&mut state.outgoing)
            };
            if stream.write_all(&bytes).is_err() {
                // The reader finds the end too, behind all that the server said before it.
                return;
            }
        }
    }

    /// Shows what was typed, when the server does not.
    pub(super) fn echo(&self, typed: &[u8]) {
        let mut state = self.lock();
        let shows = match state.choices.echo {
            Echo::Auto => !state.protocol.server_echoes(),
            Echo::On => true,
            Echo::Off => false,
        };
        if shows && state.phase == Phase::Connected && state.own.len() < OWN {
            let shown = shown(typed);
            state.own.extend_from_slice(shown.as_bytes());
            self.changed.notify_all();
        }
    }

    /// Does what the menu asks for. False when the server takes nothing more now.
    fn ask(&self, ask: Ask) -> bool {
        let mut state = self.lock();
        match ask {
            Ask::Break | Ask::AreYouThere if state.phase != Phase::Connected => return false,
            Ask::Break | Ask::AreYouThere => {
                let code = if ask == Ask::Break {
                    BREAK
                } else {
                    ARE_YOU_THERE
                };
                let sent = state.command(&[IAC, code]);
                self.changed.notify_all();
                return sent;
            }
            Ask::Enter(enter) => state.choices.enter = enter,
            Ask::Echo(echo) => state.choices.echo = echo,
            Ask::Set(set) => {
                state.choices.set = set;
                state.reading = Reading::of(set);
                state.writing = Writing::of(set);
            }
            Ask::HangUp => {
                drop(state);
                self.finish(Phase::Stopped);
            }
        }
        true
    }
}

/// What was typed as a terminal shows it. A control character is `^` and its letter, and a key that sends a sequence
/// shows nothing.
fn shown(typed: &[u8]) -> String {
    let mut out = String::new();
    if typed.first() == Some(&0x1b) && typed.len() > 1 {
        return out;
    }
    let mut after_cr = false;
    for c in String::from_utf8_lossy(typed).chars() {
        match c {
            '\n' if after_cr => {}
            '\r' | '\n' => out.push_str("\r\n"),
            '\t' => out.push(c),
            '\u{8}' | '\u{7f}' => out.push_str("\u{8} \u{8}"),
            c if (c as u32) < 0x20 => {
                out.push('^');
                out.push(char::from(c as u8 + 0x40));
            }
            c if c.is_control() => {}
            c => out.push(c),
        }
        after_cr = c == '\r';
    }
    out
}

/// Ends the connection, and the read and the write that wait on it: a server that keeps its side open holds no thread.
fn hang_up(stream: &TcpStream) {
    let _ = stream.shutdown(Shutdown::Both);
    // On Windows a call that waits already goes on waiting after that. One that begins later fails at once.
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawSocket;
        // SAFETY: the socket is open while `stream` is borrowed, and nothing here has an OVERLAPPED of its own.
        unsafe {
            windows_sys::Win32::System::IO::CancelIoEx(
                stream.as_raw_socket() as _,
                std::ptr::null(),
            );
        }
    }
}

/// Some servers send the end of a stopped output as urgent data. It belongs at its place in the stream: apart from it
/// the protocol would lose a byte in the middle of a command.
fn urgent_in_line(stream: &TcpStream) {
    #[cfg(unix)]
    {
        use std::os::fd::AsRawFd;
        let on: libc::c_int = 1;
        // SAFETY: the descriptor is open while `stream` is borrowed, and `on` is read during the call only.
        unsafe {
            libc::setsockopt(
                stream.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_OOBINLINE,
                (&raw const on).cast(),
                size_of_val(&on) as libc::socklen_t,
            );
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawSocket;
        use windows_sys::Win32::Networking::WinSock::{SO_OOBINLINE, SOL_SOCKET, setsockopt};
        let on: i32 = 1;
        // SAFETY: the socket is open while `stream` is borrowed, and `on` is read during the call only.
        unsafe {
            setsockopt(
                stream.as_raw_socket() as usize,
                SOL_SOCKET,
                SO_OOBINLINE,
                (&raw const on).cast(),
                size_of_val(&on) as i32,
            );
        }
    }
}

/// What the terminal reads.
struct Output(Arc<Link>);

impl Read for Output {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let link = &self.0;
        let mut state = link.lock();
        if !state.begun && !state.over() {
            link.begin(&mut state);
        }
        loop {
            let State { own, incoming, .. } = &mut *state;
            let from = if own.is_empty() { incoming } else { own };
            let n = from.len().min(buf.len());
            if n > 0 {
                buf[..n].copy_from_slice(&from[..n]);
                from.drain(..n);
                link.changed.notify_all();
                return Ok(n);
            }
            if state.over() {
                return Ok(0);
            }
            state = link.wait(state);
        }
    }
}

/// What the tab writes: keys, pastes and what the terminal answers.
struct Input(Arc<Link>);

impl Write for Input {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let mut state = self.0.lock();
        if state.phase != Phase::Connected {
            // Nothing is kept for a server that is not there.
            return Ok(buf.len());
        }
        let room = OUTGOING.saturating_sub(state.outgoing.len());
        if room < 64 {
            return Err(ErrorKind::WouldBlock.into());
        }
        // Two bytes for each at the most, and the rest of a letter from before.
        let n = buf.len().min(room / 2 - 8);
        let State {
            choices,
            protocol,
            writing,
            outgoing,
            ..
        } = &mut *state;
        protocol.send(&writing.write(&buf[..n]), choices.enter, outgoing);
        self.0.changed.notify_all();
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// The connection where another tab has its pty. No process belongs to it.
struct Line(Arc<Link>);

impl Pty for Line {
    fn pid(&self) -> u32 {
        0
    }

    fn resize(&self, size: Size) -> io::Result<()> {
        let mut state = self.0.lock();
        if let Some(told) = state.protocol.resize((size.cols, size.rows)) {
            state.command(&told);
            self.0.changed.notify_all();
        }
        Ok(())
    }

    fn wait(&self) -> Ended {
        let mut state = self.0.lock();
        while !state.over() {
            state = self.0.wait(state);
        }
        Ended::Exit(0)
    }

    fn close(&self) {
        self.0.finish(Phase::Stopped);
    }

    fn running(&self) -> Option<Vec<Proc>> {
        Some(Vec::new())
    }

    fn end_forcibly(&self) -> io::Result<()> {
        self.0.finish(Phase::Stopped);
        Ok(())
    }

    fn close_gated(&self) -> bool {
        false
    }
}

impl Tab {
    pub(crate) fn telnet_status(&self) -> Option<&'static str> {
        Some(self.telnet.as_ref()?.phase().state())
    }

    /// The last line of a telnet session, before the time.
    pub(super) fn telnet_line(&self) -> Option<&'static str> {
        Some(self.telnet.as_ref()?.phase().line())
    }

    /// The row draws the state of the connection.
    pub(super) fn sync_telnet(&mut self) {
        let phase = self.telnet.as_ref().map(|link| link.phase());
        self.chrome_dirty |= self.telnet_seen != phase;
        self.telnet_seen = phase;
    }

    fn telnet_connecting(&self) -> bool {
        self.telnet
            .as_ref()
            .is_some_and(|link| link.phase() == Phase::Connecting)
    }

    /// Ctrl+C and Escape stop the attempt to connect. No other key does anything before there is a server.
    pub(super) fn stops_connecting(&self, key: &RawKey<'_>) -> bool {
        key.pressed
            && self.telnet_connecting()
            && (key.logical == "Escape" || (key.mods.ctrl && key.code == "KeyC"))
            && self.stop_connecting()
    }

    /// Whether there was an attempt to stop.
    pub(super) fn stop_connecting(&self) -> bool {
        let connecting = self.telnet_connecting();
        if connecting && let Some(link) = &self.telnet {
            link.finish(Phase::Stopped);
        }
        connecting
    }

    /// The row of the tab's menus that leads to what is telnet's own.
    pub(crate) fn telnet_menu(&self) -> Option<MenuItem> {
        let link = self.telnet.as_ref()?;
        let (phase, choices) = {
            let state = link.lock();
            (state.phase, state.choices)
        };
        let stage = match phase {
            Phase::Connecting => Stage::Connecting,
            Phase::Connected => Stage::Connected,
            _ => Stage::Over,
        };
        Some(menu_item(choices, stage, sets::offered()))
    }

    pub(crate) fn telnet_ask(&mut self, now: u64, ask: Ask) {
        let Some(link) = &self.telnet else { return };
        let done = link.ask(ask);
        let notice = match ask {
            _ if !done => "Not sent: the server takes nothing now",
            Ask::Break => "Break sent",
            Ask::AreYouThere => "Asked the server whether it is there",
            _ => return,
        };
        self.viewer_notice(now, notice.into());
    }
}

#[cfg(test)]
#[path = "telnet/tests.rs"]
pub(crate) mod tests;
