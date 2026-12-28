//! A tab's threads: a reader, a writer and a waiter, and a closer while a close is under way. The UI thread (or Classic
//! mode's loop) only queues and is woken. The rules they follow are [`crate::rules`]':
//!
//! 1. the reader blocks only in its own read (on Windows, a blocking `ReadFile` on the console's output pipe, which
//!    ends once the pseudoconsole has closed; until then it keeps draining, which a close before Windows 11 24H2
//!    needs); if the tab's state panics on a chunk, it keeps draining and discards ([`Event::FeedFailed`]);
//! 2. it parses one chunk (at most 64 KiB) under the tab's lock, then lets the lock go fairly ([`FairLock`]);
//! 3. putting something in a queue never blocks: the emulator's replies drop and are counted when full;
//! 4. the writer writes replies only between input items; 5. Ctrl+C behind a paste ([`Outbox::interrupt`]);
//! 6. the close runs on the closer thread, never on the reader's or the caller's, and only once the session has
//!    produced output, its child exited, or [`CLOSE_AFTER`](crate::rules::CLOSE_AFTER) has passed ([`CloseGate`]); it waits for a
//!    resize in flight (`ResizePseudoConsole` and `ClosePseudoConsole` never overlap); the input pipe stays open
//!    until the close is done (closing it first ends the child with 0xC000013A), and [`Event::Closed`] says both are
//!    closed; a child that outlives its close by [`CLOSE_WATCH`] is told ([`Event::CloseIgnored`]); a session
//!    dropped without its close still gets one;
//! 7. no `PSEUDOCONSOLE_INHERIT_CURSOR` (the ConPTY layer's flags);
//! 8. one wake pending at a time ([`WakeFlag`]);
//! 9. a panic on any of these threads is a failure of this tab alone: the thread still does what the others wait for
//!    (a resize told as done, the input parked, the end of the output, the exit, the close), and says what failed.

use std::io::{self, Read, Write};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use parking_lot::{Condvar, Mutex};

use crate::rules::Reply;
use crate::rules::{
    Action, Admit, CLOSE_WATCH, Clock, CloseGate, FairLock, Outbox, READ_CHUNK, WakeFlag,
};
use crate::{Ended, Proc, Pty, Size, Spawned};

/// What the tab's state does with the pty's output (the emulator). It runs under the tab's lock on the reader thread
/// and must not block; its replies go into the reply queue.
pub trait Feed: Send {
    /// One chunk of output, exactly as read. Replies the program asked for are pushed onto `replies`.
    fn feed(&mut self, chunk: &[u8], replies: &mut Vec<Reply>);

    /// [`Feed::feed`] panicked and is not called again: replace what the panic may have left half done, since
    /// others go on reading it. Told before [`Event::FeedFailed`].
    fn failed(&mut self) {}
}

/// Runs `work`; `None` when it panicked (rule 9). The panic's words are the hook's to print, never the log's.
fn contained<T>(work: impl FnOnce() -> T) -> Option<T> {
    catch_unwind(AssertUnwindSafe(work)).ok()
}

/// What a session tells whoever started it, from its threads. The handler must not block (it wakes a loop).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    /// New output was parsed; sent only when no wake was pending (rule 8).
    Output,
    /// The output ended: the pty closed or its pipe broke.
    OutputEnded,
    /// The child ended. For ConPTY with no program left behind, also waits for the last output to be fed.
    Exited(Ended),
    /// The pseudoconsole and then the input were closed (the closer's close is done).
    Closed,
    /// The child still runs [`CLOSE_WATCH`] after its pseudoconsole's close (Microsoft's ConPTY can ignore a close):
    /// the window says so and asks you before it ends the tab's job; Xiu never ends it by itself.
    CloseIgnored,
    /// The tab's state panicked on a chunk of output: the output is drained and discarded from then on. Or the
    /// reading itself panicked: [`Event::OutputEnded`] follows.
    FeedFailed,
    /// A write to the pty failed: no more input reaches it.
    WriteFailed,
}

/// The handler of a session's events.
pub type Notify = Arc<dyn Fn(Event) + Send + Sync>;

/// A thread's body.
pub(crate) type Body = Box<dyn FnOnce() + Send>;

/// How a session starts its threads: `std::thread::Builder`, or a stand-in that fails, in the tests.
pub(crate) type Spawner =
    Arc<dyn Fn(&'static str, Body) -> std::io::Result<JoinHandle<()>> + Send + Sync>;

fn os_threads() -> Spawner {
    Arc::new(|name, body| thread::Builder::new().name(name.into()).spawn(body))
}

/// What the closer waits for once the pseudoconsole is closed.
struct Ends {
    /// The input's write end: the writer takes it when it starts and parks it here when it stops, so that it is
    /// closed only after the pseudoconsole (rule 6), whether or not the writer ever ran.
    input: Option<Box<dyn Write + Send>>,
    /// The writer has stopped, or never started.
    writer_done: bool,
    /// The child has ended.
    child_ended: bool,
    /// The reader has finished feeding output and sent its end event.
    output_ended: bool,
}

#[derive(Default)]
struct Threads {
    handles: Vec<JoinHandle<()>>,
    closing: bool,
}

struct Shared {
    outbox: Mutex<Outbox>,
    work: Condvar,
    /// The writer applied a size: the closer waits on it while a resize is in flight.
    resized: Condvar,
    gate: Mutex<CloseGate>,
    gate_changed: Condvar,
    wake: WakeFlag,
    ends: Mutex<Ends>,
    ends_changed: Condvar,
    closed: AtomicBool,
    clock: Arc<dyn Clock>,
    notify: Notify,
    threads: Mutex<Threads>,
    spawn: Spawner,
}

impl Shared {
    fn spawn_thread(&self, name: &'static str, body: Body) -> io::Result<()> {
        let mut threads = self.threads.lock();
        threads.handles.push((self.spawn)(name, body)?);
        Ok(())
    }

    /// A handler that panics costs its own event, not the thread that told it.
    fn tell(&self, event: Event) {
        if contained(|| (self.notify)(event)).is_none() {
            log::error!("the handler of a tab's event failed");
        }
    }

    fn close(self: &Arc<Self>, pty: &Arc<dyn Pty>) -> io::Result<()> {
        let mut threads = self.threads.lock();
        if !threads.closing {
            let s = self.clone();
            let p = pty.clone();
            let handle =
                (self.spawn)("xiu-pty-closer", Box::new(move || close_when_open(&s, &*p)))?;
            threads.handles.push(handle);
            threads.closing = true;
        }
        Ok(())
    }

    /// The writer stopped: its end of the input is parked until the pseudoconsole is closed (rule 6), or closed now
    /// when that is done already.
    fn writer_stopped(&self, writer: Option<Box<dyn Write + Send>>) {
        let late = {
            let mut ends = self.ends.lock();
            ends.writer_done = true;
            if self.closed.load(Ordering::Acquire) {
                writer
            } else {
                if writer.is_some() {
                    ends.input = writer;
                }
                None
            }
        };
        self.ends_changed.notify_all();
        drop(late);
    }
}

/// A running tab: its pty and its threads. Dropped without [`Session::close`], it still closes its pty.
pub struct Session {
    shared: Arc<Shared>,
    pty: Arc<dyn Pty>,
}

impl Session {
    /// Starts the reader, writer and waiter threads on `spawned`; `state` takes the output under its fair lock. If
    /// a thread cannot start, the threads already started and the pseudoconsole are closed by a closer, as a close
    /// would, and the error is returned.
    pub fn start<F: Feed + 'static>(
        spawned: Spawned,
        state: Arc<FairLock<F>>,
        notify: Notify,
        clock: Arc<dyn Clock>,
    ) -> std::io::Result<Session> {
        Self::start_with(spawned, state, notify, clock, os_threads())
    }

    pub(crate) fn start_with<F: Feed + 'static>(
        spawned: Spawned,
        state: Arc<FairLock<F>>,
        notify: Notify,
        clock: Arc<dyn Clock>,
        spawn: Spawner,
    ) -> std::io::Result<Session> {
        let Spawned {
            reader,
            writer,
            pty,
            ..
        } = spawned;
        pty.prepare_session_input()?;
        let shared = Arc::new(Shared {
            outbox: Mutex::new(Outbox::new()),
            work: Condvar::new(),
            resized: Condvar::new(),
            gate: Mutex::new(CloseGate::new(clock.now())),
            gate_changed: Condvar::new(),
            wake: WakeFlag::default(),
            ends: Mutex::new(Ends {
                input: Some(writer),
                writer_done: false,
                child_ended: false,
                output_ended: false,
            }),
            ends_changed: Condvar::new(),
            closed: AtomicBool::new(false),
            clock,
            notify,
            threads: Mutex::default(),
            spawn,
        });
        let session = Session { shared, pty };
        let s = session.shared.clone();
        let reader_started = session.shared.spawn_thread(
            "xiu-pty-reader",
            Box::new(move || read_loop(reader, &s, &state)),
        );
        let s = session.shared.clone();
        let p = session.pty.clone();
        let writer_started = reader_started.and_then(|_| {
            session
                .shared
                .spawn_thread("xiu-pty-writer", Box::new(move || write_loop(&s, &*p)))
        });
        if writer_started.is_err() {
            // the writer never ran: its end of the input stays parked for the closer
            session.shared.writer_stopped(None);
        }
        let s = session.shared.clone();
        let p = session.pty.clone();
        let started = writer_started.and_then(|_| {
            session
                .shared
                .spawn_thread("xiu-pty-waiter", Box::new(move || wait_for_child(&s, &p)))
        });
        match started {
            Ok(()) => Ok(session),
            Err(e) => {
                log::error!(
                    "term.open: a thread of the tab could not start ({e}); its pseudoconsole is closed"
                );
                if let Err(close) = session.close() {
                    log::error!("term.open: nor could its closer ({close})");
                }
                Err(e)
            }
        }
    }

    /// The child's process id.
    pub fn pid(&self) -> u32 {
        self.pty.pid()
    }

    /// A key's bytes, through the admission rule (rule 3).
    pub fn key(&self, bytes: &[u8]) -> Admit {
        self.queue(|o| o.key(bytes))
    }

    /// A paste, through the admission rule; bracketed when the program asked for it (mode 2004).
    pub fn paste(&self, text: &[u8], bracketed: bool) -> Admit {
        self.queue(|o| o.paste(text, bracketed))
    }

    /// Raw bytes from Classic mode's terminal ([`Outbox::raw`]): queued, or [`Admit::Wait`] until there is room.
    pub fn input(&self, bytes: &[u8]) -> Admit {
        self.queue(|o| o.raw(bytes))
    }

    /// A reply from outside the reader (the reader's own go in through [`Feed`]); dropped and counted when full.
    pub fn reply(&self, bytes: impl Into<Reply>) -> bool {
        self.queue(|o| o.reply(bytes))
    }

    /// A new size; it reaches the pty before the next write.
    pub fn resize(&self, size: Size) {
        self.queue(|o| o.resize(size))
    }

    /// Ctrl+C behind a queued paste (rule 5); the bytes of paste dropped.
    pub fn interrupt(&self) -> usize {
        self.queue(|o| o.interrupt())
    }

    /// Preserve rule 5 for the keyboard encoder's Ctrl+C, including mode 9001.
    pub fn interrupt_key(&self, bytes: &[u8]) -> usize {
        self.queue(|o| o.interrupt_key(bytes))
    }

    /// Replies dropped so far because their queue was full (`term.cap`).
    pub fn replies_dropped(&self) -> u64 {
        self.shared.outbox.lock().replies_dropped
    }

    /// The UI took the frame: the next output wakes it again (rule 8).
    pub fn frame_taken(&self) {
        self.shared.wake.lower();
    }

    /// The tab's processes (the job's), or `None` when they cannot be told (no job, or the job could not be read):
    /// an unknown tab is asked about before it closes, never taken for an idle one.
    pub fn running(&self) -> Option<Vec<Proc>> {
        self.pty.running()
    }

    /// Ends every process of the tab: only ever at your order.
    pub fn end_forcibly(&self) -> std::io::Result<()> {
        self.pty.end_forcibly()
    }

    /// Whether the close is done: the pseudoconsole and the input closed.
    pub fn is_closed(&self) -> bool {
        self.shared.closed.load(Ordering::Acquire)
    }

    /// The graceful close (rule 6): the writer stops, and the closer thread closes the pseudoconsole once the
    /// session has produced output, its child exited, or [`CLOSE_AFTER`](crate::rules::CLOSE_AFTER) has passed. Returns at once;
    /// [`Event::Closed`] says when it is done. A second call does nothing, unless the first could not start the
    /// closer.
    pub fn close(&self) -> std::io::Result<()> {
        self.shared.close(&self.pty)
    }

    /// Waits for every thread of the session to end (after the close, once the child and the output have ended).
    pub fn join(&self) {
        loop {
            let handles = std::mem::take(&mut self.shared.threads.lock().handles);
            if handles.is_empty() {
                break;
            }
            for handle in handles {
                let _ = handle.join();
            }
            // The waiter may have started the closer since the first snapshot.
        }
    }

    fn queue<R>(&self, f: impl FnOnce(&mut Outbox) -> R) -> R {
        let r = f(&mut self.shared.outbox.lock());
        self.shared.work.notify_one();
        r
    }
}

fn wait_for_child(s: &Arc<Shared>, pty: &Arc<dyn Pty>) {
    // Not known to have ended, but nothing will tell its end any more: the owner asks what still runs.
    let ended = contained(|| pty.wait()).unwrap_or(Ended::Unknown);
    s.ends.lock().child_ended = true;
    s.ends_changed.notify_all();
    s.gate.lock().child_exited();
    s.gate_changed.notify_all();

    // Closing the console ends the programs still attached to it. With any left behind, or a job that cannot
    // be read, the owner asks first (`lifecycle::Do::AskLeftBehind`).
    let alone = || {
        contained(|| pty.running())
            .flatten()
            .is_some_and(|left| left.is_empty())
    };
    if pty.close_on_exit() && alone() {
        match s.close(pty) {
            Ok(()) => {
                let mut ends = s.ends.lock();
                while !ends.output_ended {
                    s.ends_changed.wait(&mut ends);
                }
            }
            // Tell the owner so it can retry the close if the closer could not be started.
            Err(e) => log::error!("term.close: pid {}: {e}", pty.pid()),
        }
    }
    s.tell(Event::Exited(ended));
}

impl Drop for Session {
    /// A tab dropped without its close (an early return, a panic) still has its pty closed: the closer starts,
    /// gate and all; the dropping thread never waits for it.
    fn drop(&mut self) {
        if let Err(e) = self.close() {
            log::error!("term.close: a session dropped open could not start its closer: {e}");
        }
    }
}

fn read_loop<F: Feed>(mut reader: Box<dyn Read + Send>, s: &Shared, state: &FairLock<F>) {
    if contained(|| read_output(&mut *reader, s, state)).is_none() {
        log::error!("term.read: the tab's reader failed; no more of its output is read");
        s.tell(Event::FeedFailed);
    }
    contained(|| drop(reader));
    s.tell(Event::OutputEnded);
    s.ends.lock().output_ended = true;
    s.ends_changed.notify_all();
}

fn read_output<F: Feed>(reader: &mut dyn Read, s: &Shared, state: &FairLock<F>) {
    let mut buf = vec![0u8; READ_CHUNK];
    let mut broken = false;
    loop {
        let n = match reader.read(&mut buf) {
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Ok(0) | Err(_) => break,
            Ok(n) => n,
        };
        {
            let mut gate = s.gate.lock();
            gate.output();
        }
        s.gate_changed.notify_all();
        xiu_perf::counter("pty.read.bytes", n as u64);
        if broken {
            continue; // drained and discarded, so the console never blocks on a full pipe
        }
        let fed = contained(|| {
            state.with_fair(|st| {
                let mut replies = Vec::new();
                let fed = contained(|| st.feed(&buf[..n], &mut replies));
                if fed.is_none() {
                    // under the same lock: nobody sees the state in between
                    st.failed();
                }
                fed.map(|()| replies)
            })
        });
        let replies = match fed.flatten() {
            Some(replies) => replies,
            None => {
                broken = true;
                log::error!(
                    "term.read: the tab's state failed on a chunk; its output is discarded from now on"
                );
                s.tell(Event::FeedFailed);
                continue;
            }
        };
        if !replies.is_empty() {
            let mut outbox = s.outbox.lock();
            for r in replies {
                outbox.reply(r);
            }
            drop(outbox);
            s.work.notify_one();
        }
        if s.wake.raise() {
            s.tell(Event::Output);
        }
    }
}

fn write_loop(s: &Shared, pty: &dyn Pty) {
    let Some(mut writer) = s.ends.lock().input.take() else {
        s.writer_stopped(None);
        return;
    };
    if contained(|| write_input(s, pty, &mut *writer)) != Some(true) {
        // a write the close itself broke (a Unix pty's wake) is no failure to tell
        let closing = {
            let mut outbox = s.outbox.lock();
            let closing = outbox.is_stopped();
            outbox.stop();
            // a resize that panicked is over: the close waits for it
            outbox.resized();
            closing
        };
        s.resized.notify_all();
        if !closing {
            s.tell(Event::WriteFailed);
        }
    }
    // the input stays open until the pseudoconsole is closed (rule 6): parked, closed by the closer
    s.writer_stopped(Some(writer));
}

/// Writes until the session is stopped (true) or a write fails.
fn write_input(s: &Shared, pty: &dyn Pty, writer: &mut dyn Write) -> bool {
    loop {
        let mut dispatched = None;
        let action = {
            let mut outbox = s.outbox.lock();
            loop {
                if outbox.is_stopped() {
                    break None;
                }
                if let Some(a) = outbox.timed_action(&mut dispatched) {
                    break Some(a);
                }
                s.work.wait(&mut outbox);
            }
        };
        let ok = match action {
            None => return true,
            Some(Action::Resize(size)) => {
                apply_resize(s, pty, size);
                true
            }
            Some(Action::Write(bytes)) => {
                xiu_perf::since("input.to_pty_write", dispatched);
                let _write = xiu_perf::span("pty.write");
                write_chunk(s, pty, writer, &bytes).is_ok()
            }
        };
        if !ok {
            return false;
        }
    }
}

fn apply_resize(s: &Shared, pty: &dyn Pty, size: Size) {
    let result = pty.resize(size);
    s.outbox.lock().resized();
    s.resized.notify_all();
    if let Err(e) = result {
        log::debug!("the pty refused {}x{}: {e}", size.cols, size.rows);
    }
}

fn write_chunk(
    s: &Shared,
    pty: &dyn Pty,
    writer: &mut dyn Write,
    mut bytes: &[u8],
) -> io::Result<()> {
    while !bytes.is_empty() {
        match writer.write(bytes) {
            Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
            Ok(n) => bytes = &bytes[n..],
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                // Keep only the current chunk while the pipe is full. A size or close
                // can proceed immediately, even if no more input will ever be accepted.
                let mut outbox = s.outbox.lock();
                s.work.wait_while_for(
                    &mut outbox,
                    |outbox| !outbox.has_pending_resize() && !outbox.is_stopped(),
                    Duration::from_millis(10),
                );
                if outbox.is_stopped() {
                    return Ok(());
                }
                let size = outbox.take_resize();
                drop(outbox);
                if let Some(size) = size {
                    apply_resize(s, pty, size);
                }
            }
            Err(e) => return Err(e),
        }
    }
    writer.flush()
}

fn close_when_open(s: &Shared, pty: &dyn Pty) {
    if pty.close_gated() {
        let mut gate = s.gate.lock();
        while !gate.open(s.clock.now()) {
            // a real wait, at most 50 ms at a time, so a clock that is not the system's is read again
            let wait = gate.remaining(s.clock.now()).min(Duration::from_millis(50));
            s.gate_changed
                .wait_for(&mut gate, wait.max(Duration::from_millis(1)));
        }
    }
    {
        let mut outbox = s.outbox.lock();
        outbox.stop();
        s.work.notify_all();
        // a size already handed to the writer is applied first: the close never frees the pseudoconsole while
        // ResizePseudoConsole is using it
        while outbox.is_resizing() {
            s.resized.wait(&mut outbox);
        }
    }
    if contained(|| pty.close()).is_none() {
        log::error!("term.close: pid {}: its close failed", pty.pid());
    }
    let closed_at = s.clock.now();
    let input = {
        let mut ends = s.ends.lock();
        // the writer parks the input once it sees the stop; one blocked in a write the close did not break is
        // waited for no longer than the watch
        while !ends.writer_done && s.clock.now().saturating_sub(closed_at) < CLOSE_WATCH {
            s.ends_changed
                .wait_for(&mut ends, Duration::from_millis(50));
        }
        s.closed.store(true, Ordering::Release);
        ends.input.take()
    };
    contained(|| drop(input)); // the input's end, closed only now
    s.tell(Event::Closed);
    // the watch: a child that outlives its close is told, never ended
    let ignored = {
        let mut ends = s.ends.lock();
        while !ends.child_ended && s.clock.now().saturating_sub(closed_at) < CLOSE_WATCH {
            s.ends_changed
                .wait_for(&mut ends, Duration::from_millis(50));
        }
        !ends.child_ended
    };
    if ignored {
        log::warn!(
            "term.close: pid {} still runs {} s after its pseudoconsole's close",
            pty.pid(),
            CLOSE_WATCH.as_secs()
        );
        s.tell(Event::CloseIgnored);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rules::CLOSE_AFTER;
    use std::sync::atomic::AtomicUsize;
    use std::sync::mpsc;
    use std::time::Instant;

    /// A clock the test moves; it counts its reads, so a test knows the closer has looked again.
    #[derive(Default)]
    struct FakeClock {
        now: Mutex<Duration>,
        reads: AtomicUsize,
    }

    impl FakeClock {
        fn advance(&self, by: Duration) {
            *self.now.lock() += by;
        }
        fn reads(&self) -> usize {
            self.reads.load(Ordering::SeqCst)
        }
    }

    impl Clock for FakeClock {
        fn now(&self) -> Duration {
            self.reads.fetch_add(1, Ordering::SeqCst);
            *self.now.lock()
        }
    }

    /// What happened, in order, across the threads.
    #[derive(Clone, Default)]
    struct Log(Arc<Mutex<Vec<String>>>);

    impl Log {
        fn push(&self, what: impl Into<String>) {
            self.0.lock().push(what.into());
        }
        fn all(&self) -> Vec<String> {
            self.0.lock().clone()
        }
        fn has(&self, what: &str) -> bool {
            self.0.lock().iter().any(|e| e == what)
        }
        fn at(&self, what: &str) -> usize {
            self.0.lock().iter().position(|e| e == what).unwrap()
        }
    }

    /// A gate a fake blocks on while it is set.
    #[derive(Clone, Default)]
    struct Hold(Arc<(Mutex<bool>, Condvar)>);

    impl Hold {
        fn set(&self, on: bool) {
            *self.0.0.lock() = on;
            self.0.1.notify_all();
        }
        /// Blocks while set; true when it had to wait.
        fn pass(&self) -> bool {
            let mut held = self.0.0.lock();
            let waited = *held;
            while *held {
                self.0.1.wait(&mut held);
            }
            waited
        }
    }

    /// A pty that records which thread closed it, holds a resize open while told to (a `ResizePseudoConsole` in
    /// flight), notes a close that came during one, and ends its child when told.
    struct FakePty {
        log: Log,
        closed_on: Mutex<Option<String>>,
        exit: Mutex<Option<mpsc::Receiver<Ended>>>,
        resize_hold: Hold,
        in_resize: AtomicBool,
        overlap: AtomicBool,
        close_on_exit: AtomicBool,
        descendants: Mutex<Vec<Proc>>,
    }

    impl Pty for FakePty {
        fn pid(&self) -> u32 {
            42
        }
        fn resize(&self, size: Size) -> std::io::Result<()> {
            self.in_resize.store(true, Ordering::SeqCst);
            self.log
                .push(format!("resize begin {}x{}", size.cols, size.rows));
            self.resize_hold.pass();
            self.log.push(format!("resize {}x{}", size.cols, size.rows));
            self.in_resize.store(false, Ordering::SeqCst);
            Ok(())
        }
        fn wait(&self) -> Ended {
            let rx = self.exit.lock().take();
            rx.and_then(|r| r.recv().ok()).unwrap_or(Ended::Unknown)
        }
        fn close(&self) {
            if self.in_resize.load(Ordering::SeqCst) {
                self.overlap.store(true, Ordering::SeqCst);
            }
            let name = thread::current().name().unwrap_or("?").to_string();
            self.log.push(format!("close on {name}"));
            *self.closed_on.lock() = Some(name);
        }
        fn running(&self) -> Option<Vec<Proc>> {
            Some(self.descendants.lock().clone())
        }
        fn end_forcibly(&self) -> std::io::Result<()> {
            panic!("the fake must never force an end")
        }
        fn close_on_exit(&self) -> bool {
            self.close_on_exit.load(Ordering::Relaxed)
        }
    }

    /// Output the test hands over chunk by chunk; ends when its sender is dropped.
    struct ChanReader {
        rx: mpsc::Receiver<Vec<u8>>,
        pending: Vec<u8>,
    }

    impl Read for ChanReader {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            if self.pending.is_empty() {
                match self.rx.recv() {
                    Ok(chunk) => self.pending = chunk,
                    Err(_) => return Ok(0),
                }
            }
            let n = self.pending.len().min(buf.len());
            buf[..n].copy_from_slice(&self.pending[..n]);
            self.pending.drain(..n);
            Ok(n)
        }
    }

    /// Input written: logged; blocks while held (a program that never reads), saying once that it is blocked.
    struct LogWriter {
        log: Log,
        hold: Hold,
        nonblocking: bool,
    }

    impl Write for LogWriter {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            let held = *self.hold.0.0.lock();
            if self.nonblocking && held && buf.len() > 1 {
                self.log
                    .push(format!("write {}", String::from_utf8_lossy(&buf[..1])));
                return Ok(1);
            }
            if held {
                self.log.push("write blocked");
                if self.nonblocking {
                    return Err(std::io::ErrorKind::WouldBlock.into());
                }
            }
            self.hold.pass();
            self.log
                .push(format!("write {}", String::from_utf8_lossy(buf)));
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl Drop for LogWriter {
        fn drop(&mut self) {
            self.log.push("input closed");
        }
    }

    /// The state: logs each chunk fed, answers `?` with a reply, and panics on the chunk it is told to.
    struct Echo {
        log: Log,
        reply: Vec<u8>,
        fed: usize,
        panic_on: Option<usize>,
    }

    impl Feed for Echo {
        fn feed(&mut self, chunk: &[u8], replies: &mut Vec<Reply>) {
            self.fed += 1;
            if self.panic_on == Some(self.fed) {
                panic!("a broken emulator (this panic is the test's)");
            }
            self.log
                .push(format!("feed {}", String::from_utf8_lossy(chunk)));
            if chunk.contains(&b'?') {
                replies.push(self.reply.clone().into());
            }
        }
    }

    /// Everything a session is started on, and the test's ends of it.
    struct Parts {
        spawned: Option<Spawned>,
        log: Log,
        out: Option<mpsc::Sender<Vec<u8>>>,
        exit: mpsc::Sender<Ended>,
        hold: Hold,
        clock: Arc<FakeClock>,
        pty: Arc<FakePty>,
        notify: Notify,
        events: mpsc::Receiver<Event>,
        state: Arc<FairLock<Echo>>,
    }

    fn parts(reply: &[u8]) -> Parts {
        let log = Log::default();
        let (out_tx, out_rx) = mpsc::channel();
        let (exit_tx, exit_rx) = mpsc::channel();
        let (ev_tx, ev_rx) = mpsc::channel();
        let hold = Hold::default();
        let pty = Arc::new(FakePty {
            log: log.clone(),
            closed_on: Mutex::new(None),
            exit: Mutex::new(Some(exit_rx)),
            resize_hold: Hold::default(),
            in_resize: AtomicBool::new(false),
            overlap: AtomicBool::new(false),
            close_on_exit: AtomicBool::new(false),
            descendants: Mutex::default(),
        });
        let state = Arc::new(FairLock::new(Echo {
            log: log.clone(),
            reply: reply.to_vec(),
            fed: 0,
            panic_on: None,
        }));
        let ev_tx = Mutex::new(ev_tx);
        let notify: Notify = Arc::new(move |e| {
            let _ = ev_tx.lock().send(e);
        });
        Parts {
            spawned: Some(Spawned {
                reader: Box::new(ChanReader {
                    rx: out_rx,
                    pending: Vec::new(),
                }),
                writer: Box::new(LogWriter {
                    log: log.clone(),
                    hold: hold.clone(),
                    nonblocking: false,
                }),
                pty: pty.clone(),
                data: None,
            }),
            log,
            out: Some(out_tx),
            exit: exit_tx,
            hold,
            clock: Arc::new(FakeClock::default()),
            pty,
            notify,
            events: ev_rx,
            state,
        }
    }

    impl Parts {
        fn start(&mut self, spawn: Spawner) -> std::io::Result<Session> {
            Session::start_with(
                self.spawned.take().unwrap(),
                self.state.clone(),
                self.notify.clone(),
                self.clock.clone(),
                spawn,
            )
        }
        fn send(&self, chunk: &[u8]) {
            self.out.as_ref().unwrap().send(chunk.to_vec()).unwrap();
        }
    }

    struct Rig {
        session: Session,
        p: Parts,
    }

    impl std::ops::Deref for Rig {
        type Target = Parts;
        fn deref(&self) -> &Parts {
            &self.p
        }
    }

    fn rig(reply: &[u8]) -> Rig {
        let mut p = parts(reply);
        let session = p.start(os_threads()).unwrap();
        Rig { session, p }
    }

    fn conpty_rig(reply: &[u8]) -> Rig {
        let mut p = parts(reply);
        p.pty.close_on_exit.store(true, Ordering::Relaxed);
        p.spawned.as_mut().unwrap().writer = Box::new(LogWriter {
            log: p.log.clone(),
            hold: p.hold.clone(),
            nonblocking: true,
        });
        let session = p.start(os_threads()).unwrap();
        Rig { session, p }
    }

    /// Threads as the system starts them, except those named in `fail` while it holds them.
    fn failing(fail: Arc<Mutex<Vec<&'static str>>>) -> Spawner {
        Arc::new(move |name, body| {
            if fail.lock().contains(&name) {
                return Err(std::io::Error::other(format!("{name} refused by the test")));
            }
            thread::Builder::new().name(name.into()).spawn(body)
        })
    }

    fn wait_for(what: impl Fn() -> bool) {
        let until = Instant::now() + Duration::from_secs(10);
        while !what() {
            assert!(Instant::now() < until, "timed out");
            thread::sleep(Duration::from_millis(2));
        }
    }

    fn wait_event(p: &Parts, want: Event) {
        let until = Instant::now() + Duration::from_secs(10);
        loop {
            let left = until.saturating_duration_since(Instant::now());
            match p.events.recv_timeout(left) {
                Ok(e) if e == want => return,
                Ok(_) => continue,
                Err(_) => panic!("no {want:?}"),
            }
        }
    }

    /// Ends the session: the child and the output end, the close is done, every thread joined. The events left.
    fn finish(r: Rig) -> Vec<Event> {
        let Rig { session, mut p } = r;
        p.out.take();
        let _ = p.exit.send(Ended::Exit(0));
        p.hold.set(false);
        p.pty.resize_hold.set(false);
        session.close().unwrap();
        p.clock.advance(CLOSE_AFTER + CLOSE_WATCH);
        session.join();
        p.events.try_iter().collect()
    }

    #[test]
    fn interrupted_drain_keeps_the_last_output_after_close() {
        struct Interrupted(bool);
        impl Read for Interrupted {
            fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
                if std::mem::take(&mut self.0) {
                    return Err(std::io::ErrorKind::Interrupted.into());
                }
                Ok(0)
            }
        }
        let mut p = parts(b"");
        let spawned = p.spawned.as_mut().unwrap();
        let reader = std::mem::replace(&mut spawned.reader, Box::new(std::io::empty()));
        spawned.reader = Box::new(Interrupted(true).chain(reader));
        let session = p.start(os_threads()).unwrap();
        session.close().unwrap();
        p.clock.advance(CLOSE_AFTER);
        wait_event(&p, Event::Closed);
        p.send(b"last record");
        let log = p.log.clone();
        let events = finish(Rig { session, p });
        assert!(events.contains(&Event::OutputEnded));
        assert!(log.has("feed last record"));
    }

    #[test]
    fn the_close_runs_on_the_closer_thread_never_the_callers_or_the_readers() {
        let r = rig(b"");
        r.send(b"hello");
        wait_for(|| r.log.has("feed hello"));
        r.session.close().unwrap();
        wait_event(&r, Event::Closed);
        assert_eq!(r.pty.closed_on.lock().as_deref(), Some("xiu-pty-closer"));
        assert!(r.session.is_closed());
        finish(r);
    }

    #[test]
    fn the_close_waits_for_output_or_ten_seconds_and_the_input_stays_open_until_it() {
        let r = rig(b"");
        r.session.close().unwrap();
        // no output, the clock still: no close
        thread::sleep(Duration::from_millis(100));
        assert!(!r.log.has("close on xiu-pty-closer"));
        assert!(
            !r.log.has("input closed"),
            "the input closed before the pseudoconsole"
        );
        r.clock.advance(CLOSE_AFTER - Duration::from_millis(1));
        let seen = r.clock.reads();
        wait_for(|| r.clock.reads() >= seen + 2); // the closer looked at the clock again
        assert!(!r.log.has("close on xiu-pty-closer"));
        r.clock.advance(Duration::from_millis(1));
        wait_event(&r, Event::Closed);
        // Closed means the pseudoconsole and then the input are closed
        assert!(r.log.has("input closed"), "{:?}", r.log.all());
        assert!(
            r.log.at("close on xiu-pty-closer") < r.log.at("input closed"),
            "the pseudoconsole closes before its input: {:?}",
            r.log.all()
        );
        finish(r);
    }

    /// `Closed` means the input is closed too, even when the writer was blocked in a write as the close came.
    #[test]
    fn the_input_closes_after_a_blocked_writer_stops_and_only_then_is_closed_told() {
        let r = rig(b"");
        r.send(b"prompt");
        wait_for(|| r.log.has("feed prompt"));
        r.hold.set(true);
        r.session.key(b"a");
        wait_for(|| r.log.has("write blocked"));
        r.session.close().unwrap();
        wait_for(|| r.log.has("close on xiu-pty-closer"));
        let seen = r.clock.reads();
        wait_for(|| r.clock.reads() >= seen + 2); // the closer is waiting for the writer
        assert!(
            !r.events.try_iter().any(|e| e == Event::Closed),
            "Closed was told while the input was still open"
        );
        assert!(!r.log.has("input closed"));
        r.hold.set(false);
        wait_event(&r, Event::Closed);
        assert!(r.log.at("close on xiu-pty-closer") < r.log.at("input closed"));
        finish(r);
    }

    #[test]
    fn output_opens_the_close_gate_at_once() {
        let r = rig(b"");
        r.session.close().unwrap();
        thread::sleep(Duration::from_millis(50));
        assert!(!r.log.has("close on xiu-pty-closer"));
        r.send(b"first output");
        wait_event(&r, Event::Closed);
        finish(r);
    }

    /// `ClosePseudoConsole` frees the pseudoconsole, so it never runs while the writer is inside
    /// `ResizePseudoConsole` on the same handle: the fake's resize is held open while the close is asked.
    #[test]
    fn the_close_never_runs_while_a_resize_is_inside_the_pty() {
        let r = rig(b"");
        r.send(b"prompt"); // the gate opens
        wait_for(|| r.log.has("feed prompt"));
        r.pty.resize_hold.set(true);
        r.session.resize(Size::cells(80, 25));
        wait_for(|| r.log.has("resize begin 80x25")); // the writer is inside the pty's resize
        r.session.close().unwrap();
        // a close that does not wait shows within microseconds; give it half a second
        let until = Instant::now() + Duration::from_millis(500);
        while Instant::now() < until && !r.log.has("close on xiu-pty-closer") {
            thread::sleep(Duration::from_millis(2));
        }
        r.pty.resize_hold.set(false);
        wait_event(&r, Event::Closed);
        assert!(!r.pty.overlap.load(Ordering::SeqCst), "{:?}", r.log.all());
        assert!(r.log.at("resize 80x25") < r.log.at("close on xiu-pty-closer"));
        finish(r);
    }

    #[test]
    fn a_reader_kept_busy_while_input_never_drains_queues_then_drops_replies() {
        let r = rig(&[b'r'; 1024]);
        // the program never reads its input: the writer blocks inside the paste's first part
        r.hold.set(true);
        assert_eq!(
            r.session.paste(&vec![b'p'; 1024 * 1024], true),
            Admit::Queued
        );
        wait_for(|| r.log.has("write blocked"));
        // and floods queries: 64 replies of 1 KiB fill their queue, the other 136 drop
        for i in 0..200 {
            r.send(format!("{i}?").as_bytes());
        }
        r.send(b"end"); // fed after every reply above is queued or dropped
        wait_for(|| r.log.has("feed end"));
        let fed = r
            .log
            .all()
            .iter()
            .filter(|e| e.starts_with("feed "))
            .count();
        assert_eq!(fed, 201, "the reader kept parsing");
        assert_eq!(r.session.replies_dropped(), 136);
        finish(r);
    }

    /// The reader parses under the tab's fair lock (rule 2; the lock itself is pinned in rules.rs).
    #[test]
    fn the_reader_feeds_under_the_fair_lock() {
        const SOURCE: &str = include_str!("session.rs");
        let body = SOURCE.split("fn read_output<F: Feed>").nth(1).unwrap();
        let body = body.split("\nfn ").next().unwrap();
        assert!(body.contains("state.with_fair(|st| {"));
        assert!(!body.contains("state.with(|"));
    }

    #[test]
    fn a_resize_reaches_the_pty_before_the_next_write() {
        let r = rig(b"");
        r.hold.set(true);
        r.session.key(b"a");
        wait_for(|| r.log.has("write blocked")); // the writer is blocked on "a"
        r.session.resize(Size::cells(80, 25));
        r.session.key(b"b");
        r.hold.set(false);
        wait_for(|| r.log.has("write b"));
        let log: Vec<String> = r
            .log
            .all()
            .into_iter()
            .filter(|e| {
                (e.starts_with("write ") && e != "write blocked") || e.starts_with("resize 8")
            })
            .collect();
        assert_eq!(log[..3], ["write a", "resize 80x25", "write b"]);
        finish(r);
    }

    #[test]
    fn one_wake_is_sent_until_the_frame_is_taken() {
        let r = rig(b"");
        for c in ["a", "b", "c"] {
            r.send(c.as_bytes());
        }
        wait_for(|| r.log.has("feed c"));
        let wakes = r.events.try_iter().filter(|e| *e == Event::Output).count();
        assert_eq!(wakes, 1);
        r.session.frame_taken();
        r.send(b"d");
        wait_event(&r, Event::Output);
        finish(r);
    }

    #[test]
    fn the_childs_end_and_the_outputs_end_are_told() {
        let mut r = rig(b"");
        r.p.exit.send(Ended::Exit(3)).unwrap();
        wait_event(&r, Event::Exited(Ended::Exit(3)));
        r.p.out.take();
        wait_event(&r, Event::OutputEnded);
        finish(r);
    }

    #[test]
    fn conpty_delivers_late_output_before_the_childs_end_is_reported() {
        let mut r = conpty_rig(b"");
        r.send(b"prompt");
        wait_event(&r, Event::Output);
        r.session.frame_taken();
        r.session.close().unwrap();
        wait_event(&r, Event::Closed);

        r.exit.send(Ended::Exit(3)).unwrap();
        assert_eq!(
            r.events.recv_timeout(Duration::from_millis(250)),
            Err(mpsc::RecvTimeoutError::Timeout),
            "the output pipe is still open"
        );
        r.send(b"late output");
        r.p.out.take();
        assert_eq!(
            r.events.recv_timeout(Duration::from_secs(2)),
            Ok(Event::Output)
        );
        assert_eq!(
            r.events.recv_timeout(Duration::from_secs(2)),
            Ok(Event::OutputEnded)
        );
        assert_eq!(
            r.events.recv_timeout(Duration::from_secs(2)),
            Ok(Event::Exited(Ended::Exit(3)))
        );
        assert!(r.log.has("feed late output"));
        let log = r.log.clone();
        finish(r);
        assert_eq!(
            log.all()
                .iter()
                .filter(|e| e.starts_with("close on "))
                .count(),
            1
        );
    }

    #[test]
    fn conpty_closes_after_a_silent_child_exits() {
        let mut r = conpty_rig(b"");
        r.exit.send(Ended::Exit(0)).unwrap();
        assert_eq!(
            r.events.recv_timeout(Duration::from_secs(2)),
            Ok(Event::Closed)
        );
        // The fake pipe stays open until the console close has been observed.
        r.p.out.take();
        wait_event(&r, Event::Exited(Ended::Exit(0)));
        finish(r);
    }

    #[test]
    fn conpty_with_grandchildren_reports_the_exit_and_waits_for_the_owners_close() {
        let mut r = conpty_rig(b"");
        r.pty.descendants.lock().push(Proc {
            pid: 43,
            name: "worker.exe".into(),
            idle_helper: false,
        });
        r.exit.send(Ended::Exit(0)).unwrap();
        assert_eq!(
            r.events.recv_timeout(Duration::from_secs(2)),
            Ok(Event::Exited(Ended::Exit(0)))
        );
        assert!(!r.log.all().iter().any(|e| e.starts_with("close on ")));
        r.session.close().unwrap();
        wait_event(&r, Event::Closed);
        r.p.out.take();
        finish(r);
    }

    #[test]
    fn conpty_merges_resizes_during_output_and_a_stalled_input_write() {
        let r = conpty_rig(b"");
        r.hold.set(true);
        assert_eq!(r.session.key(b"ab"), Admit::Queued);
        wait_for(|| r.log.has("write blocked"));
        r.pty.resize_hold.set(true);
        r.session.resize(Size::cells(80, 25));
        wait_for(|| r.log.has("resize begin 80x25"));
        for cols in 81..=160 {
            r.send(b"busy output");
            r.session.resize(Size::cells(cols, 30));
        }
        r.send(b"last output");
        wait_for(|| r.log.has("feed last output"));
        r.pty.resize_hold.set(false);
        wait_for(|| r.log.has("resize 160x30"));
        assert_eq!(
            r.log
                .all()
                .iter()
                .filter(|e| e.starts_with("resize begin"))
                .cloned()
                .collect::<Vec<_>>(),
            ["resize begin 80x25", "resize begin 160x30"]
        );
        r.hold.set(false);
        wait_for(|| r.log.has("write b"));
        assert_eq!(
            r.log
                .all()
                .iter()
                .filter(|e| matches!(e.as_str(), "write a" | "write b" | "write ab"))
                .cloned()
                .collect::<Vec<_>>(),
            ["write a", "write b"]
        );
        finish(r);
    }

    #[test]
    fn conpty_stalled_input_reader_bounds_queues_and_closes_without_waiting() {
        let r = conpty_rig(&[b'r'; 1024]);
        r.hold.set(true);
        r.session.key(b"a");
        wait_for(|| r.log.has("write blocked"));
        for _ in 0..200 {
            r.send(b"?");
        }
        r.send(b"last output");
        wait_for(|| r.log.has("feed last output"));
        assert_eq!(r.session.replies_dropped(), 136);
        assert_eq!(r.session.shared.outbox.lock().reply_bytes(), 64 * 1024);
        r.session.close().unwrap();
        wait_event(&r, Event::Closed);
        assert!(r.log.has("input closed"));
        assert_eq!(r.session.shared.outbox.lock().reply_bytes(), 0);
        finish(r);
    }

    #[test]
    fn a_stopped_output_reader_releases_the_pipe_before_reporting_its_end() {
        struct BrokenReader(Log);
        impl Read for BrokenReader {
            fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
                Err(io::ErrorKind::BrokenPipe.into())
            }
        }
        impl Drop for BrokenReader {
            fn drop(&mut self) {
                self.0.push("output pipe released");
            }
        }

        let mut p = parts(b"");
        p.pty.close_on_exit.store(true, Ordering::Relaxed);
        p.spawned.as_mut().unwrap().reader = Box::new(BrokenReader(p.log.clone()));
        let notify = p.notify.clone();
        let log = p.log.clone();
        p.notify = Arc::new(move |event| {
            if event == Event::OutputEnded {
                log.push("output end notified");
            }
            notify(event);
        });
        let session = p.start(os_threads()).unwrap();
        wait_event(&p, Event::OutputEnded);
        p.exit.send(Ended::Exit(1)).unwrap();
        wait_event(&p, Event::Exited(Ended::Exit(1)));
        let log = p.log.clone();
        finish(Rig { session, p });
        assert!(log.at("output pipe released") < log.at("output end notified"));
    }

    /// A close the console ignores (Microsoft's ConPTY closed while its child started) is told once the watch has
    /// passed, on the test's clock.
    #[test]
    fn a_child_that_outlives_its_close_is_told_once_the_watch_has_passed() {
        let r = rig(b"");
        r.send(b"prompt");
        wait_for(|| r.log.has("feed prompt"));
        r.session.close().unwrap();
        wait_event(&r, Event::Closed);
        r.clock.advance(CLOSE_WATCH - Duration::from_millis(1));
        let seen = r.clock.reads();
        wait_for(|| r.clock.reads() >= seen + 2);
        assert!(
            !r.events.try_iter().any(|e| e == Event::CloseIgnored),
            "told before the watch had passed"
        );
        r.clock.advance(Duration::from_millis(1));
        wait_event(&r, Event::CloseIgnored);
        finish(r);
    }

    #[test]
    fn a_child_that_ends_after_its_close_is_not_told_as_ignored() {
        let r = rig(b"");
        r.send(b"prompt");
        wait_for(|| r.log.has("feed prompt"));
        r.session.close().unwrap();
        wait_event(&r, Event::Closed);
        r.exit.send(Ended::Exit(0)).unwrap();
        wait_event(&r, Event::Exited(Ended::Exit(0)));
        let left = finish(r); // the clock passes the watch
        assert!(!left.contains(&Event::CloseIgnored), "{left:?}");
    }

    /// A tab whose owner drops its session without closing it still has its pty closed.
    #[test]
    fn a_dropped_session_still_closes_its_pty() {
        let Rig { session, mut p } = rig(b"");
        p.send(b"prompt");
        wait_for(|| p.log.has("feed prompt"));
        drop(session);
        wait_event(&p, Event::Closed);
        assert_eq!(p.pty.closed_on.lock().as_deref(), Some("xiu-pty-closer"));
        p.out.take();
        let _ = p.exit.send(Ended::Exit(0));
    }

    /// A thread that cannot start leaves no console behind: the threads started and the pseudoconsole are
    /// closed by a closer, the input after the pseudoconsole.
    #[test]
    fn a_thread_that_cannot_start_still_closes_the_pty_and_then_the_input() {
        for refused in ["xiu-pty-waiter", "xiu-pty-writer"] {
            let mut p = parts(b"");
            let fail = Arc::new(Mutex::new(vec![refused]));
            assert!(p.start(failing(fail)).is_err(), "{refused}");
            p.send(b"prompt"); // the reader runs: the gate opens
            wait_event(&p, Event::Closed);
            assert_eq!(p.pty.closed_on.lock().as_deref(), Some("xiu-pty-closer"));
            assert!(
                p.log.at("close on xiu-pty-closer") < p.log.at("input closed"),
                "{refused}: {:?}",
                p.log.all()
            );
            p.out.take();
            let _ = p.exit.send(Ended::Exit(0));
            p.clock.advance(CLOSE_WATCH); // the closer's watch ends
        }
    }

    /// A closer that cannot start leaves the session closable.
    #[test]
    fn a_close_whose_closer_cannot_start_can_be_asked_again() {
        let mut p = parts(b"");
        let fail = Arc::new(Mutex::new(Vec::new()));
        let session = p.start(failing(fail.clone())).unwrap();
        p.send(b"prompt");
        wait_for(|| p.log.has("feed prompt"));
        fail.lock().push("xiu-pty-closer");
        assert!(session.close().is_err());
        fail.lock().clear();
        session.close().unwrap();
        wait_event(&p, Event::Closed);
        p.out.take();
        let _ = p.exit.send(Ended::Exit(0));
        p.clock.advance(CLOSE_WATCH);
        session.join();
    }

    /// The tab's state panicking on a chunk never stops the drain: the console must never block on a full pipe, and the
    /// end of the output is still told.
    #[test]
    fn a_state_that_panics_is_told_and_the_output_is_still_drained_to_its_end() {
        let mut r = rig(b"");
        r.state.with(|e| e.panic_on = Some(2));
        r.send(b"one");
        r.send(b"two");
        wait_event(&r, Event::FeedFailed);
        r.send(b"three");
        r.p.out.take();
        wait_event(&r, Event::OutputEnded); // "three" was read and discarded
        assert!(r.log.has("feed one") && !r.log.has("feed three"));
        finish(r);
    }

    /// Where a session's thread panics.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Broken {
        Read,
        Write,
        Resize,
        Wait,
        Running,
        Close,
        InputDrop,
        OutputDrop,
        Notify(Event),
    }

    fn fails(at: Broken, here: Broken) {
        assert!(at != here, "{at:?} failed (this panic is the test's)");
    }

    /// A pty, its reader, its writer and the handler of its events, one of which panics.
    struct Breaking<T>(Broken, T);

    impl Read for Breaking<Box<dyn Read + Send>> {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let n = self.1.read(buf)?;
            fails(self.0, Broken::Read);
            Ok(n)
        }
    }

    impl Write for Breaking<Box<dyn Write + Send>> {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            fails(self.0, Broken::Write);
            self.1.write(buf)
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    impl<T> Drop for Breaking<T> {
        fn drop(&mut self) {
            let held = std::any::type_name::<T>();
            if held.contains("Write") {
                fails(self.0, Broken::InputDrop);
            } else if held.contains("Read") {
                fails(self.0, Broken::OutputDrop);
            }
        }
    }

    impl Pty for Breaking<Arc<FakePty>> {
        fn pid(&self) -> u32 {
            self.1.pid()
        }
        fn resize(&self, size: Size) -> io::Result<()> {
            fails(self.0, Broken::Resize);
            self.1.resize(size)
        }
        fn wait(&self) -> Ended {
            let ended = self.1.wait();
            fails(self.0, Broken::Wait);
            ended
        }
        fn close(&self) {
            self.1.close();
            fails(self.0, Broken::Close);
        }
        fn running(&self) -> Option<Vec<Proc>> {
            fails(self.0, Broken::Running);
            self.1.running()
        }
        fn end_forcibly(&self) -> io::Result<()> {
            self.1.end_forcibly()
        }
        fn close_on_exit(&self) -> bool {
            self.1.close_on_exit()
        }
    }

    /// Whichever thread panics, the owner is told of the failure where there is one to tell, of the exit, of the
    /// output's end and of the close, and every thread ends: the join returns.
    #[test]
    fn a_panic_on_any_of_the_threads_still_ends_them_all_and_tells_the_owner() {
        use Broken::*;
        for at in [
            Read,
            Write,
            Resize,
            Wait,
            Running,
            Close,
            InputDrop,
            OutputDrop,
            Notify(Event::Output),
            Notify(Event::Closed),
        ] {
            let mut p = parts(b"");
            p.pty.close_on_exit.store(true, Ordering::Relaxed);
            let Spawned { reader, writer, .. } = p.spawned.take().unwrap();
            p.spawned = Some(Spawned {
                reader: Box::new(Breaking(at, reader)),
                writer: Box::new(Breaking(at, writer)),
                pty: Arc::new(Breaking(at, p.pty.clone())),
                data: None,
            });
            let told = p.notify.clone();
            p.notify = Arc::new(move |event| {
                told(event);
                fails(at, Notify(event));
            });
            let session = p.start(os_threads()).unwrap();
            p.send(b"prompt");
            let mut seen: Vec<Event> = Vec::new();
            let mut until = |p: &Parts, want: Event| {
                while !seen.contains(&want) {
                    let next = p.events.recv_timeout(Duration::from_secs(10));
                    seen.push(next.unwrap_or_else(|_| panic!("{at:?}: no {want:?}")));
                }
            };
            if at != Read {
                until(&p, Event::Output);
            }
            session.resize(Size::cells(80, 25));
            session.key(b"a");
            match at {
                Read => until(&p, Event::FeedFailed),
                Write | Resize => until(&p, Event::WriteFailed),
                _ => wait_for(|| p.log.has("write a")),
            }
            p.exit.send(Ended::Exit(0)).unwrap();
            if at == Running {
                // what still runs could not be read: the exit is told, and the owner closes
                until(&p, Event::Exited(Ended::Exit(0)));
            }
            session.close().unwrap();
            until(&p, Event::Closed);
            p.out.take();
            until(&p, Event::OutputEnded);
            let how = if at == Wait {
                Ended::Unknown
            } else {
                Ended::Exit(0)
            };
            until(&p, Event::Exited(how));
            p.clock.advance(CLOSE_AFTER + CLOSE_WATCH);
            session.join();
            assert!(session.is_closed(), "{at:?}");
            seen.extend(p.events.try_iter());
            assert_eq!(seen.contains(&Event::FeedFailed), at == Read, "{at:?}");
            let write = matches!(at, Write | Resize);
            assert_eq!(seen.contains(&Event::WriteFailed), write, "{at:?}");
            assert!(p.log.has("input closed"), "{at:?}: {:?}", p.log.all());
        }
    }

    /// The state is told of its failure before the owner is, and under the lock.
    #[test]
    fn a_state_that_panicked_may_put_itself_right_before_anyone_reads_it() {
        struct Half(&'static str);
        impl Feed for Half {
            fn feed(&mut self, _: &[u8], _: &mut Vec<Reply>) {
                self.0 = "half done";
                panic!("a broken emulator (this panic is the test's)");
            }
            fn failed(&mut self) {
                self.0 = "put right";
                panic!("and again (this panic is the test's)");
            }
        }
        let mut p = parts(b"");
        let state = Arc::new(FairLock::new(Half("whole")));
        let session = Session::start_with(
            p.spawned.take().unwrap(),
            state.clone(),
            p.notify.clone(),
            p.clock.clone(),
            os_threads(),
        )
        .unwrap();
        p.send(b"x");
        wait_event(&p, Event::FeedFailed);
        assert_eq!(state.with(|h| h.0), "put right");
        // and the second failure did not stop the drain
        p.send(b"y");
        finish(Rig { session, p });
    }
}
