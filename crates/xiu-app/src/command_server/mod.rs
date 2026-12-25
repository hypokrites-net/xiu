//! One nonblocking connection per worker. Only the event-loop thread executes commands.
//! No caller bytes, output, window data or OS errors enter the audit record.
#[cfg(test)]
mod tests;
#[cfg(target_os = "linux")]
mod unix;
#[cfg(windows)]
mod windows;

use std::collections::{HashMap, VecDeque};
use std::io::{self, Read, Write};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use xiu_command::session::OTHER_SESSION;
use xiu_command::wire::{self, AnswerEncoder, Call, Chunk, Decoder, Direction, Message, Progress};
use xiu_command::{Caller, Context, Output, OutputClosed, Rating, Registry, Status, Where, check};

use crate::window::tabs;

/// Socket and pipe endpoints are owned by these workers. No worker waits indefinitely
/// for the UI or a client, including during a partially successful start.
#[derive(Default)]
pub(crate) struct Server {
    stop: Arc<AtomicBool>,
    workers: Vec<JoinHandle<()>>,
    address: Option<String>,
}

impl Server {
    pub(crate) fn start(dispatch: Dispatcher) -> io::Result<Self> {
        let mut server = Self::default();
        #[cfg(windows)]
        windows::start(&mut server, dispatch)?;
        #[cfg(target_os = "linux")]
        unix::start(&mut server, dispatch)?;
        Ok(server)
    }

    /// Where `xiu` reaches this window (`XIU_SOCKET`). None when no text can hold it.
    pub(crate) fn address(&self) -> Option<String> {
        self.address.clone()
    }

    fn spawn(&mut self, worker: impl FnOnce(&AtomicBool) + Send + 'static) -> io::Result<()> {
        let stop = self.stop.clone();
        self.workers.push(
            thread::Builder::new()
                .name("xiu-command".into())
                .spawn(move || worker(&stop))?,
        );
        Ok(())
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        for worker in &self.workers {
            worker.thread().unpark();
        }
        for worker in self.workers.drain(..) {
            let _ = worker.join();
        }
    }
}

trait Connection: Read + Write {
    /// On Windows we must first read from this pipe, then identify the writer.
    fn caller(&self) -> io::Result<Caller>;
    fn disconnected(&self) -> bool;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Decision {
    Allowed,
    Peer,
    Account,
    Integrity,
    Session,
    Admin,
    Unknown,
    Frame,
    Timeout,
    Cancelled,
    Tab,
    Address,
    Limit,
}

#[derive(Debug)]
struct Reply {
    decision: Decision,
    status: Status,
    chunks: Vec<Chunk>,
}

impl Reply {
    fn new(decision: Decision, status: Status) -> Self {
        Self {
            decision,
            status,
            chunks: Vec::new(),
        }
    }

    fn refused(decision: Decision) -> Self {
        Self::new(decision, Status::Refused)
    }
}

impl Output for Reply {
    fn stdout(&mut self, bytes: &[u8]) -> Result<(), OutputClosed> {
        self.chunks
            .extend(bytes.chunks(wire::CHUNK_MAX).map(|b| Chunk::Out(b.into())));
        Ok(())
    }
    fn stderr(&mut self, bytes: &[u8]) -> Result<(), OutputClosed> {
        self.chunks
            .extend(bytes.chunks(wire::CHUNK_MAX).map(|b| Chunk::Err(b.into())));
        Ok(())
    }
}

fn authorize(rating: Rating, peer: Caller) -> Result<(), Decision> {
    if check(rating, peer) {
        Ok(())
    } else if !peer.account_matches {
        Err(Decision::Account)
    } else if !peer.integrity_at_least_window {
        Err(Decision::Integrity)
    } else if !peer.same_session {
        Err(Decision::Session)
    } else {
        Err(Decision::Admin)
    }
}

#[derive(Default)]
struct Openings(VecDeque<Instant>);

impl Openings {
    const A_MINUTE: usize = 8;

    // The UI serializes reservations across all connections. Count successful
    // requests only. A tab whose child fails to start still occupies its slot.
    fn permits(&mut self, now: Instant, count: usize) -> bool {
        while self
            .0
            .front()
            .is_some_and(|then| now.duration_since(*then) >= Duration::from_secs(60))
        {
            self.0.pop_front();
        }
        count < tabs::LIMIT && self.0.len() < Self::A_MINUTE
    }
}

struct Pending {
    call: Call,
    result: mpsc::SyncSender<Reply>,
}

type Wake = dyn Fn(&Dispatcher, u64) + Send + Sync;

struct Queue {
    registry: Registry,
    wake: Box<Wake>,
    next: AtomicU64,
    pending: Mutex<HashMap<u64, Pending>>,
    openings: Mutex<Openings>,
}

/// The queue holds at most one request per worker. A stale wake cannot run
/// another client's request. No queue lock is held across the wake or command.
#[derive(Clone)]
pub(crate) struct Dispatcher(Arc<Queue>);

/// An action succeeded. An explicit tab selects its own title even in the background.
pub(super) struct Change {
    pub(super) tab: Option<u64>,
}

impl Dispatcher {
    pub(crate) fn new(wake: impl Fn(&Self, u64) + Send + Sync + 'static) -> Self {
        Self(Arc::new(Queue {
            registry: xiu_command::builtins(),
            wake: Box::new(wake),
            next: AtomicU64::new(1),
            pending: Mutex::default(),
            openings: Mutex::default(),
        }))
    }

    fn submit(&self, call: Call, cancelled: impl Fn() -> bool) -> Reply {
        let (result, rx) = mpsc::sync_channel(1);
        let ticket = self.0.next.fetch_add(1, Ordering::Relaxed);
        self.0
            .pending
            .lock()
            .unwrap()
            .insert(ticket, Pending { call, result });
        (self.0.wake)(self, ticket);
        let started = Instant::now();
        loop {
            match rx.try_recv() {
                Ok(reply) => return reply,
                Err(mpsc::TryRecvError::Disconnected) => break,
                Err(mpsc::TryRecvError::Empty) => {}
            }
            if cancelled() || wire::is_late(started.elapsed()) {
                break;
            }
            thread::park_timeout(RETRY);
        }
        self.0.pending.lock().unwrap().remove(&ticket);
        Reply::new(Decision::Cancelled, Status::Failed)
    }

    /// Called once on the UI thread for a ticket. Tab 0 is the console, which is always there and none of
    /// `tab_ids`.
    pub(super) fn execute(
        &self,
        ticket: u64,
        ctx: &mut dyn Context,
        tab_ids: &[u64],
    ) -> Option<Change> {
        let pending = self.0.pending.lock().unwrap().remove(&ticket)?;
        let call = pending.call;
        let (command, args) = self.0.registry.lookup(&call.args)?;
        let address = xiu_command::session_address(command.name(), args);
        let reply = if call.tab.is_some_and(|id| id != 0 && !tab_ids.contains(&id)) {
            let mut reply = Reply::new(Decision::Tab, Status::Failed);
            reply.chunks.push(Chunk::Err(b"tab unknown\n".to_vec()));
            reply
        } else if let Some(url) = address
            && let Err(reason) = tabs::plan(url, false)
        {
            // A command ticket is never a local viewer gesture. Report the
            // same static refusal as the window, without echoing the address.
            let mut reply = Reply::refused(Decision::Address);
            reply
                .chunks
                .push(Chunk::Err(format!("{reason}\n").into_bytes()));
            reply
        } else {
            // "new" is an argument of "tab" in the registry. Both aliases
            // spend the same opening budget across connections.
            self.run(
                if address.is_some() {
                    &["open"]
                } else {
                    command.name()
                },
                tab_ids.len(),
                Instant::now(),
                |out| command.run(ctx, args, out),
            )
        };
        let changed = reply.status == Status::Done && command.rating() == Rating::Act;
        let _ = pending.result.send(reply);
        changed.then_some(Change { tab: call.tab })
    }

    fn run(
        &self,
        path: &[&str],
        tabs: usize,
        now: Instant,
        run: impl FnOnce(&mut Reply) -> Status,
    ) -> Reply {
        let opening = matches!(path, ["tab", "new"] | ["open"]);
        if opening && !self.0.openings.lock().unwrap().permits(now, tabs) {
            let mut reply = Reply::refused(Decision::Limit);
            let why = format!(
                "xiu: a window holds {} tabs, and xiu opens at most {} a minute\n",
                tabs::LIMIT,
                Openings::A_MINUTE
            );
            let _ = reply.stderr(why.as_bytes());
            return reply;
        }
        let mut reply = Reply::new(Decision::Allowed, Status::Failed);
        reply.status = run(&mut reply);
        if opening && reply.status == Status::Done {
            self.0.openings.lock().unwrap().0.push_back(now);
        }
        reply
    }
}

const RETRY: Duration = Duration::from_millis(5);

fn read_call(
    peer: &mut impl Connection,
    start: Instant,
    stop: &AtomicBool,
) -> Result<Call, Decision> {
    let mut decoder = Decoder::new(Direction::Call);
    let mut buf = [0; 8192];
    loop {
        if stop.load(Ordering::Acquire) {
            return Err(Decision::Cancelled);
        }
        if wire::is_late(start.elapsed()) {
            return Err(Decision::Timeout);
        }
        match peer.read(&mut buf) {
            Ok(0) => return Err(Decision::Frame),
            Ok(n) => match decoder.push(&buf[..n]) {
                Progress::NeedMore => {}
                Progress::Message {
                    message: Message::Call(call),
                    ..
                } => {
                    if wire::is_late(start.elapsed()) {
                        return Err(Decision::Timeout);
                    }
                    return Ok(call);
                }
                _ => return Err(Decision::Frame),
            },
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => thread::park_timeout(RETRY),
            Err(_) => return Err(Decision::Cancelled),
        }
    }
}

fn answer(peer: &mut impl Connection, reply: Reply, stop: &AtomicBool) {
    let mut encoder = AnswerEncoder::default();
    let start = Instant::now();
    for chunk in reply.chunks.into_iter().chain([Chunk::End(reply.status)]) {
        let Ok(frame) = encoder.encode(&chunk) else {
            return;
        };
        let mut remaining = frame.as_slice();
        while !remaining.is_empty()
            && !stop.load(Ordering::Acquire)
            && !wire::is_late(start.elapsed())
        {
            match peer.write(remaining) {
                Ok(0) => return,
                Ok(n) => remaining = &remaining[n..],
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => thread::park_timeout(RETRY),
                Err(_) => return,
            }
        }
        if !remaining.is_empty() {
            return;
        }
    }
}

fn request(
    peer: &mut impl Connection,
    dispatch: &Dispatcher,
    stop: &AtomicBool,
    start: Instant,
    id: &mut usize,
) -> Reply {
    let call = match read_call(peer, start, stop) {
        Ok(call) => call,
        Err(kind) => return Reply::refused(kind),
    };
    let registry = &dispatch.0.registry;
    let command = registry.lookup(&call.args).map(|(command, _)| command);
    if let Some(command) = command {
        *id = registry.audit_id(command.name());
    }
    let Ok(caller) = peer.caller() else {
        return Reply::refused(Decision::Peer);
    };
    // The decoder rejects trailing data in one read. Check already queued
    // bytes at a read boundary too, without waiting for EOF or another frame.
    // Identify the writer before this probe (Windows uses the last read).
    match peer.read(&mut [0]) {
        Ok(0) => {}
        Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
        _ => return Reply::refused(Decision::Frame),
    }
    if let Err(kind) = authorize(command.map_or(Rating::Query, |cmd| cmd.rating()), caller) {
        let mut reply = Reply::refused(kind);
        let why = match kind {
            Decision::Session => OTHER_SESSION,
            Decision::Integrity => "the Xiu window runs with more rights than this program",
            _ => return reply,
        };
        let _ = reply.stderr(format!("xiu: {why}\n").as_bytes());
        return reply;
    }
    if command.is_none_or(|cmd| cmd.runs_on() != Where::UiThread) {
        return Reply::new(Decision::Unknown, Status::Usage);
    }
    let cancelled = || stop.load(Ordering::Acquire) || peer.disconnected();
    if cancelled() {
        return Reply::new(Decision::Cancelled, Status::Failed);
    }
    dispatch.submit(call, cancelled)
}

// Keep private strings out of the log interface entirely.
struct Audit {
    id: usize,
    kind: Decision,
    code: u8,
    ms: u128,
}

impl std::fmt::Display for Audit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "cli.call id={} check={:?} exit={} ms={}",
            self.id, self.kind, self.code, self.ms
        )
    }
}

fn serve(peer: &mut impl Connection, dispatch: &Dispatcher, stop: &AtomicBool) {
    serve_logged(peer, dispatch, stop, |record| log::info!("{record}"));
}

fn serve_logged(
    peer: &mut impl Connection,
    dispatch: &Dispatcher,
    stop: &AtomicBool,
    mut record: impl FnMut(Audit),
) {
    let start = Instant::now();
    let mut id = 0;
    let reply = request(peer, dispatch, stop, start, &mut id);
    let (kind, code) = (reply.decision, reply.status.code());
    answer(peer, reply, stop);
    record(Audit {
        id,
        kind,
        code,
        ms: start.elapsed().as_millis(),
    });
}
