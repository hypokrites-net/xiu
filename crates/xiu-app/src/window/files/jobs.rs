//! What takes its time: to copy, move and delete between any two places, beside the window. A file is written under
//! another name and gets its own when it is whole, nothing is written over without an answer, and what was moved is
//! deleted where it came from only after all of it has arrived.
use super::names::{numbered, plain, refused};
use super::source::*;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// So deep folders are followed. A server could have no end of them.
const DEEP: usize = 64;
/// So many things are counted before, and so many faults told one by one.
const COUNTED: usize = 200_000;
const TOLD: usize = 50;
/// Where one connection both reads and writes and can do only one at a time, it changes after so much.
const TURN: usize = 32 * 1024 * 1024;
const TICK: Duration = Duration::from_millis(100);
const PART: &str = ".xiu-part";
/// So much is taken of a file of which a server does not say how large it is. It could go on for ever.
const UNSAID: u64 = 1 << 30;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Act {
    Copy,
    Move,
    /// To where it can be brought back from.
    Recycle,
    /// For good.
    Delete,
    /// All into one zip archive beside them.
    Zip,
    /// Each archive into a new folder beside it.
    Unzip,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Answer {
    Skip,
    Both,
    Replace,
    Merge,
    Stop,
}

/// Something of this name is there already.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Clash {
    pub new: Entry,
    pub there: Entry,
}

impl Clash {
    /// What can be answered, the safest first. A folder is never replaced.
    pub(crate) fn answers(&self) -> &'static [Answer] {
        use Answer::*;
        match (self.new.kind, self.there.kind) {
            (Kind::Folder, Kind::Folder) => &[Merge, Both, Skip, Stop],
            (Kind::File, Kind::File) => &[Skip, Both, Replace, Stop],
            _ => &[Skip, Both, Stop],
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum End {
    Done,
    Stopped,
    /// The connection has gone. It can go on with a new one.
    Lost(String),
}

#[derive(Default)]
pub(crate) struct State {
    pub done: u64,
    /// None while it is counted.
    pub total: Option<u64>,
    pub files: usize,
    pub now: String,
    pub clash: Option<Clash>,
    /// The number of the question that is or was asked last. An answer is only for the one that it was given to.
    pub asked: u64,
    answer: Option<(Answer, bool)>,
    pub held: bool,
    stop: bool,
    pub faults: Vec<String>,
    /// Those that are not in `faults` any more.
    pub more_faults: usize,
    pub end: Option<End>,
    /// What stands in the folder now that was asked for, and where it was if it was moved by its name alone.
    pub made: Vec<(Vec<u8>, Option<Vec<u8>>)>,
    pub ran: Duration,
}

/// What survives a stop, so that it can go on.
#[derive(Default)]
struct Memory {
    whole: HashSet<Vec<u8>>,
    /// Of a file that is to be there: the one that is not whole, and what the other one was like.
    parts: HashMap<Vec<u8>, (Vec<u8>, Entry)>,
    /// Of an archive that is being unpacked: the folder that was made for it.
    unpacked: HashMap<Vec<u8>, Vec<u8>>,
    for_all: HashMap<bool, Answer>,
}

pub(crate) struct Order {
    pub act: Act,
    pub from: Link,
    pub items: Vec<Vec<u8>>,
    /// Those of them that a question showed as no folder. A yes to one file is none to a whole folder.
    pub files: HashSet<Vec<u8>>,
    /// Where to, and into which folder. Deleting has none.
    pub to: Option<(Link, Vec<u8>)>,
}

pub(crate) struct Job {
    pub order: Mutex<Order>,
    state: Mutex<State>,
    memory: Mutex<Memory>,
    changed: Condvar,
    poke: Box<dyn Fn() + Send + Sync>,
}

enum Halt {
    Stopped,
    Lost(Fault),
}

type Whole = Result<bool, Halt>;

impl Job {
    pub(crate) fn new(order: Order, poke: impl Fn() + Send + Sync + 'static) -> Arc<Self> {
        Arc::new(Self {
            order: Mutex::new(order),
            state: Mutex::default(),
            memory: Mutex::default(),
            changed: Condvar::new(),
            poke: Box::new(poke),
        })
    }

    pub(crate) fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn memory(&self) -> MutexGuard<'_, Memory> {
        self.memory.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn order(&self) -> MutexGuard<'_, Order> {
        self.order.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Runs beside the window.
    pub(crate) fn start(self: &Arc<Self>) {
        let job = self.clone();
        let thread = std::thread::Builder::new().name("files".into());
        if thread.spawn(move || job.run()).is_err() {
            self.state().end = Some(End::Lost("It could not be started.".into()));
        }
    }

    pub(crate) fn hold(&self, held: bool) {
        self.state().held = held;
        self.changed.notify_all();
    }

    pub(crate) fn stop(&self) {
        self.state().stop = true;
        self.changed.notify_all();
    }

    /// To question `number`. `all` is for what comes later, too: files and folders apart.
    /// Whether it was taken.
    pub(crate) fn answer(&self, number: u64, answer: Answer, all: bool) -> bool {
        let mut state = self.state();
        let fits = |c: &Clash| c.answers().contains(&answer);
        let taken = state.asked == number && state.clash.as_ref().is_some_and(fits);
        if taken {
            state.answer = Some((answer, all));
            self.changed.notify_all();
        }
        taken
    }

    /// After a stop or a lost connection, where it stopped. `link` is the new connection to a place that went.
    pub(crate) fn go_on(self: &Arc<Self>, link: Option<&Link>) {
        if let Some(link) = link {
            let mut order = self.order();
            if order.from.same_place(link) {
                order.from = link.clone();
            }
            if let Some((to, _)) = &mut order.to
                && to.same_place(link)
            {
                *to = link.clone();
            }
        }
        let mut state = self.state();
        *state = State {
            made: std::mem::take(&mut state.made),
            asked: state.asked,
            ..State::default()
        };
        drop(state);
        self.start();
    }

    /// Nobody goes on with it: what is not whole goes. It asks the place, so not from the window's thread.
    pub(crate) fn forget(&self) {
        let parts: Vec<_> = self
            .memory()
            .parts
            .drain()
            .map(|(_, (part, _))| part)
            .collect();
        let to = self.order().to.clone();
        if let Some((to, _)) = to {
            for part in parts {
                let mut to = to.lock();
                let _ = to.close();
                let _ = to.delete(&part, false);
            }
        }
    }

    pub(crate) fn run(&self) {
        let (act, from, items, to) = {
            let order = self.order();
            (
                order.act,
                order.from.clone(),
                order.items.clone(),
                order.to.clone(),
            )
        };
        let work = Work {
            job: self,
            act,
            from,
            to: to.as_ref().map(|(link, _)| link.clone()),
            since: Instant::now(),
            told: std::cell::Cell::new(Instant::now()),
        };
        let result = work.all(&items, to.as_ref().map(|(_, into)| into.as_slice()));
        let mut state = self.state();
        state.ran = work.since.elapsed();
        state.clash = None;
        state.end = Some(match result {
            Ok(()) => End::Done,
            Err(Halt::Stopped) => End::Stopped,
            Err(Halt::Lost(fault)) => End::Lost(fault.words),
        });
        drop(state);
        (self.poke)();
    }
}

struct Work<'a> {
    job: &'a Job,
    act: Act,
    from: Link,
    to: Option<Link>,
    since: Instant,
    told: std::cell::Cell<Instant>,
}

impl Work<'_> {
    fn all(&self, items: &[Vec<u8>], into: Option<&[u8]>) -> Result<(), Halt> {
        match (self.act, into) {
            (Act::Zip, Some(into)) => {
                self.count(items)?;
                return self.zip(items, into);
            }
            // How much is in an archive stands in it, and is counted when it is opened.
            (Act::Unzip, Some(into)) => {
                for item in items {
                    self.unzip(item, into)?;
                }
                return Ok(());
            }
            _ => {}
        }
        self.count(items)?;
        for item in items {
            if self.job.memory().whole.contains(item) {
                continue;
            }
            let whole = match (self.act, into) {
                (Act::Copy | Act::Move, Some(into)) => self.bring(item, into)?,
                (Act::Recycle, _) => {
                    self.now(item)?;
                    let gone = self.from.lock().recycle(item);
                    self.check(item, gone)?.is_some()
                }
                (Act::Delete, _) => self.delete(item, 0)?,
                _ => false,
            };
            if whole {
                self.job.memory().whole.insert(item.clone());
            }
        }
        Ok(())
    }

    /// Waits while it is held. Every step comes by here.
    fn go(&self) -> Result<(), Halt> {
        let mut state = self.job.state();
        while state.held && !state.stop {
            state = self
                .job
                .changed
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
        }
        state.ran = self.since.elapsed();
        if state.stop {
            Err(Halt::Stopped)
        } else {
            Ok(())
        }
    }

    fn poke(&self) {
        if self.told.get().elapsed() >= TICK {
            self.told.set(Instant::now());
            (self.job.poke)();
        }
    }

    fn now(&self, path: &[u8]) -> Result<(), Halt> {
        self.go()?;
        let name = split(path).map_or(path, |(_, name)| name);
        self.job.state().now = plain(name);
        self.poke();
        Ok(())
    }

    fn tell(&self, path: &[u8], why: &str) {
        let name = split(path).map_or(path, |(_, name)| name);
        let mut state = self.job.state();
        if state.faults.len() < TOLD {
            state.faults.push(format!("{}: {why}", plain(name)));
        } else {
            state.more_faults += 1;
        }
    }

    /// None when it did not work, which is told. A lost connection ends everything.
    fn check<T>(&self, path: &[u8], result: Done<T>) -> Result<Option<T>, Halt> {
        match result {
            Ok(value) => Ok(Some(value)),
            Err(fault) if fault.why == Why::Lost => Err(Halt::Lost(fault)),
            Err(fault) => {
                self.tell(path, &fault.words);
                Ok(None)
            }
        }
    }

    fn list(&self, folder: &[u8]) -> Result<Option<Vec<Entry>>, Halt> {
        let mut all = Vec::new();
        let listed = self.from.lock().list(folder, &mut |batch| {
            all.extend(batch);
            all.len() < MOST && !self.stopped()
        });
        self.go()?;
        Ok(self.check(folder, listed)?.map(|()| all))
    }

    /// A list without an end ends with the job.
    fn stopped(&self) -> bool {
        self.job.state().stop
    }

    /// Whether this was shown as a file when somebody said yes to it, and is a folder now.
    fn grew(&self, item: &[u8], facts: &Entry) -> bool {
        let grew = facts.kind == Kind::Folder && self.job.order().files.contains(item);
        if grew {
            self.tell(item, "it was a file and is a folder now");
        }
        grew
    }

    /// How much there is to do, as far as it can be told without much asking.
    fn count(&self, items: &[Vec<u8>]) -> Result<(), Halt> {
        if self.act == Act::Recycle {
            return Ok(());
        }
        let (mut bytes, mut files, mut sure) = (0u64, 0, true);
        let mut left: Vec<(Vec<u8>, usize)> = Vec::new();
        let mut add = |entry: &Entry| {
            files += 1;
            sure &= entry.kind != Kind::File || entry.size.is_some();
            bytes = bytes.saturating_add(entry.size.unwrap_or(0));
            files < COUNTED
        };
        for item in items {
            self.go()?;
            // What is wrong with it is told when its turn comes.
            let Ok(facts) = self.from.lock().facts(item) else {
                continue;
            };
            add(&facts);
            if facts.kind == Kind::Folder {
                left.push((item.clone(), 0));
            }
        }
        let mut more = true;
        while let Some((folder, deep)) = left.pop().filter(|_| more) {
            self.go()?;
            let _ = self.from.lock().list(&folder, &mut |batch| {
                for entry in &batch {
                    more &= add(entry);
                    if entry.kind == Kind::Folder && is_real(entry) && deep < DEEP {
                        left.push((join(&folder, &entry.name), deep + 1));
                    }
                }
                more && !self.stopped()
            });
        }
        self.job.state().total = (sure && more).then_some(bytes);
        Ok(())
    }

    /// One of the things that were chosen comes into the folder `into`.
    fn bring(&self, item: &[u8], into: &[u8]) -> Whole {
        let to = self.to.as_ref().unwrap();
        self.now(item)?;
        let Some((parent, name)) = split(item) else {
            self.tell(item, "a whole disk is not copied");
            return Ok(false);
        };
        let Some(facts) = self.check(item, self.from.lock().facts(item))? else {
            return Ok(false);
        };
        if self.grew(item, &facts) {
            return Ok(false);
        }
        let windows = to.at.windows_names();
        let same = self.from.same_place(to);
        if same && facts.kind == Kind::Folder && within(into, item, windows) {
            self.tell(item, "a folder cannot go into itself");
            return Ok(false);
        }
        let stays = same && within(parent, into, windows) && within(into, parent, windows);
        if stays && self.act == Act::Move {
            return Ok(true);
        }
        let mut name = name.to_vec();
        if stays {
            let Some(other) = self.other_name(into, &name)? else {
                return Ok(false);
            };
            name = other;
        }
        let made = self.one(item, &facts, into, &name, 0)?;
        if let Some((path, renamed)) = &made.at {
            let before = renamed.then(|| item.to_vec());
            self.job.state().made.push((path.clone(), before));
        }
        Ok(made.whole)
    }

    fn other_name(&self, into: &[u8], name: &[u8]) -> Result<Option<Vec<u8>>, Halt> {
        let to = self.to.as_ref().unwrap();
        for number in 2..1000 {
            let other = numbered(name, number);
            let path = join(into, &other);
            match to.lock().facts(&path) {
                Ok(_) => {}
                Err(fault) if fault.why == Why::NotFound => return Ok(Some(other)),
                Err(fault) => return self.check(&path, Err(fault)),
            }
        }
        self.tell(name, "there are too many of this name");
        Ok(None)
    }

    /// One thing under the name `name` in the folder `into`, with all that is in it.
    fn one(
        &self,
        item: &[u8],
        facts: &Entry,
        into: &[u8],
        name: &[u8],
        deep: usize,
    ) -> Result<Made, Halt> {
        let to = self.to.as_ref().unwrap();
        self.now(item)?;
        if let Some(why) = refused(name, to.at.windows_names()) {
            self.tell(item, why);
            return Ok(Made::none());
        }
        // On one disk a link goes as it is. It is never followed.
        let moves = self.act == Act::Move && self.from.same(to);
        let kind = facts.kind;
        if !moves && !matches!(kind, Kind::File | Kind::Folder) {
            let link = kind == Kind::Link;
            let why = if link {
                "a link is not copied"
            } else {
                "it is no file"
            };
            self.tell(item, why);
            return Ok(Made::none());
        }
        if deep > DEEP {
            self.tell(item, "it lies too deep");
            return Ok(Made::none());
        }
        let mut path = join(into, name);
        let mut there = match to.lock().facts(&path) {
            Ok(there) => Some(there),
            Err(fault) if fault.why == Why::NotFound => None,
            Err(fault) => {
                self.check(&path, Err::<(), _>(fault))?;
                return Ok(Made::none());
            }
        };
        if let Some(old) = &there {
            let new = Entry {
                name: name.to_vec(),
                ..facts.clone()
            };
            let clash = Clash {
                new,
                there: old.clone(),
            };
            match self.ask(clash)? {
                Answer::Stop => return Err(Halt::Stopped),
                Answer::Skip => return Ok(Made::none()),
                Answer::Both => {
                    let Some(other) = self.other_name(into, name)? else {
                        return Ok(Made::none());
                    };
                    path = join(into, &other);
                    there = None;
                }
                Answer::Replace | Answer::Merge => {}
            }
        }
        let merges = there.is_some() && kind == Kind::Folder;
        if there.is_some() && !merges && self.from.same_place(to) && path == item {
            self.tell(item, "it is the same file");
            return Ok(Made::none());
        }
        if moves && !merges {
            let done = self.put(item, &path, there.is_some());
            if !matches!(&done, Err(fault) if fault.why == Why::Across) {
                let whole = self.check(item, done)?.is_some();
                if whole {
                    self.job.state().files += 1;
                }
                // What was written over does not come back with the name.
                let at = whole.then_some((path, there.is_none()));
                return Ok(Made { whole, at });
            }
        }
        match kind {
            Kind::Folder => self.folder(item, &path, merges, deep),
            Kind::File => self.file(item, facts, path, there),
            _ => {
                self.tell(item, "a link is not copied to another disk");
                Ok(Made::none())
            }
        }
    }

    fn ask(&self, clash: Clash) -> Result<Answer, Halt> {
        let folder = clash.new.kind == Kind::Folder;
        let known = self.job.memory().for_all.get(&folder).copied();
        if let Some(answer) = known.filter(|answer| clash.answers().contains(answer)) {
            return Ok(answer);
        }
        let mut state = self.job.state();
        state.clash = Some(clash);
        state.asked += 1;
        state.answer = None;
        drop(state);
        (self.job.poke)();
        let mut state = self.job.state();
        let (answer, all) = loop {
            if state.stop {
                state.clash = None;
                return Err(Halt::Stopped);
            }
            if let Some(answer) = state.answer.take() {
                break answer;
            }
            state = self
                .job
                .changed
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
        };
        state.clash = None;
        drop(state);
        if all {
            self.job.memory().for_all.insert(folder, answer);
        }
        Ok(answer)
    }

    fn folder(&self, item: &[u8], path: &[u8], there: bool, deep: usize) -> Result<Made, Halt> {
        let to = self.to.as_ref().unwrap();
        // Before the new one is made, which could be in it by another way.
        let Some(inside) = self.list(item)? else {
            return Ok(Made::none());
        };
        if !there && self.check(path, to.lock().make_folder(path))?.is_none() {
            return Ok(Made::none());
        }
        let mut whole = true;
        for entry in inside {
            let inner = join(item, &entry.name);
            if !is_real(&entry) {
                self.tell(&entry.name, "its name leads out of the folder");
                whole = false;
                continue;
            }
            if self.job.memory().whole.contains(&inner) {
                continue;
            }
            // What the list said can have changed, and only this is about the thing itself.
            let facts = self.from.lock().facts(&inner);
            let Some(facts) = self.check(&inner, facts)? else {
                whole = false;
                continue;
            };
            let made = self.one(&inner, &facts, path, &entry.name, deep + 1)?;
            if made.whole {
                self.job.memory().whole.insert(inner);
            }
            whole &= made.whole;
        }
        if whole && self.act == Act::Move {
            let gone = self.from.lock().delete(item, true);
            whole = self.check(item, gone)?.is_some();
        }
        Ok(Made {
            whole,
            at: Some((path.to_vec(), false)),
        })
    }

    /// `there` is what somebody said yes to write over.
    fn file(
        &self,
        item: &[u8],
        facts: &Entry,
        path: Vec<u8>,
        there: Option<Entry>,
    ) -> Result<Made, Halt> {
        let to = self.to.as_ref().unwrap();
        let mut path = path.as_slice();
        let Some((part, mut at)) = self.part(facts, path)? else {
            return Ok(Made::none());
        };
        self.job.state().done += at;
        let known = facts.size.filter(|size| *size > 0);
        let result = self.pour(item, known, &part, &mut at);
        let closed = self.from.lock().close();
        let result = match result {
            Err(Halt::Stopped) => {
                // What has arrived stays until somebody goes on with it or forgets it.
                let _ = to.lock().close();
                return Err(Halt::Stopped);
            }
            Err(Halt::Lost(fault)) => Err(fault),
            Ok(done) => done.and(closed),
        };
        let result = result
            .and_then(|()| to.lock().close())
            .and_then(|()| match known {
                Some(size) if size != at => Err(Fault::other("it ended early")),
                _ => Ok(()),
            });
        // It can have taken long. What came there meanwhile is not what the yes was for.
        let first = path;
        let other;
        let mut over = there.is_some();
        if let (Ok(()), Some(old)) = (&result, &there) {
            let now = to.lock().facts(path);
            let same =
                |now: &Entry| (now.kind, now.size, now.time) == (old.kind, old.size, old.time);
            match now {
                Ok(now) if same(&now) => {}
                Err(fault) if fault.why == Why::NotFound => over = false,
                Err(fault) if fault.why == Why::Lost => return Err(Halt::Lost(fault)),
                _ => {
                    let (into, name) = split(path).unwrap_or((path, b""));
                    let Some(free) = self.other_name(into, name)? else {
                        return Ok(Made::none());
                    };
                    self.tell(
                        path,
                        "it changed there meanwhile, so the new one got a name of its own",
                    );
                    other = join(into, &free);
                    path = &other;
                    over = false;
                }
            }
        }
        let result = result.and_then(|()| {
            if !self.from.at.here() {
                to.lock().mark_foreign(&part);
            }
            self.put(&part, path, over)
        });
        if let Err(fault) = result {
            if fault.why != Why::Lost {
                self.job.memory().parts.remove(first);
                let mut to = to.lock();
                let _ = to.close();
                let _ = to.delete(&part, false);
            }
            self.check(item, Err::<(), _>(fault))?;
            return Ok(Made::none());
        }
        self.job.memory().parts.remove(first);
        self.job.state().files += 1;
        let mut whole = true;
        if self.act == Act::Move {
            // Only what was copied is deleted, not what somebody wrote there meanwhile.
            let now = self.from.lock().facts(item);
            let same = |now: &Entry| {
                (now.kind, now.size, now.time) == (facts.kind, facts.size, facts.time)
            };
            if now.as_ref().is_ok_and(same) {
                let gone = self.from.lock().delete(item, false);
                whole = self.check(item, gone)?.is_some();
            } else {
                self.tell(
                    item,
                    "it changed meanwhile, so it was copied and not deleted",
                );
                whole = false;
            }
        }
        Ok(Made {
            whole,
            at: Some((path.to_vec(), false)),
        })
    }

    /// The file that is written until it is whole, and how much of it is there. Only one that this job made itself is
    /// gone on with, and only for a file that is still the same.
    fn part(&self, facts: &Entry, path: &[u8]) -> Result<Option<(Vec<u8>, u64)>, Halt> {
        let to = self.to.as_ref().unwrap();
        let known = self.job.memory().parts.remove(path);
        if let Some((part, of)) = known {
            let there = to.lock().facts(&part);
            if let Ok(Entry {
                kind: Kind::File,
                size: Some(at),
                ..
            }) = there
                && of == *facts
                && facts.size.is_some_and(|size| at <= size)
            {
                self.job
                    .memory()
                    .parts
                    .insert(path.to_vec(), (part.clone(), of));
                return Ok(Some((part, at)));
            }
            let gone = to.lock().delete(&part, false);
            if matches!(&gone, Err(fault) if fault.why == Why::Lost) {
                self.check(path, gone)?;
            }
        }
        for number in 1..100 {
            let end = if number == 1 {
                PART.into()
            } else {
                format!("{PART}{number}")
            };
            let part = [path, end.as_bytes()].concat();
            let made = to.lock().make_file(&part);
            if matches!(&made, Err(fault) if fault.why == Why::Exists) {
                continue;
            }
            if self.check(path, made)?.is_none() {
                return Ok(None);
            }
            let kept = (part.clone(), facts.clone());
            self.job.memory().parts.insert(path.to_vec(), kept);
            return Ok(Some((part, 0)));
        }
        self.tell(path, "there are too many beginnings of it");
        Ok(None)
    }

    /// Not more than the file was said to have: a server could go on for ever.
    fn pour(
        &self,
        item: &[u8],
        size: Option<u64>,
        part: &[u8],
        at: &mut u64,
    ) -> Result<Done<()>, Halt> {
        let to = self.to.as_ref().unwrap();
        // A server that does one thing at a time would begin anew for every piece.
        let turn = if self.from.same(to) && self.from.at.not_secret() {
            TURN
        } else {
            1
        };
        loop {
            let mut bytes = Vec::new();
            let mut ended = false;
            while bytes.len() < turn && !ended {
                self.go()?;
                let from = *at + bytes.len() as u64;
                let left = size.map_or(PIECE as u64, |size| size.saturating_sub(from));
                let most = left.min(PIECE as u64) as usize;
                if most == 0 {
                    break;
                }
                let read = self.from.lock().read(item, from, most);
                match read {
                    Ok(mut more) => {
                        more.truncate(most);
                        ended = more.is_empty();
                        bytes.append(&mut more);
                    }
                    Err(fault) => return Ok(Err(fault)),
                }
            }
            if bytes.is_empty() {
                return Ok(Ok(()));
            }
            if size.is_none() && !self.from.at.here() && *at >= UNSAID {
                let words = "the server does not say how large it is, and it has no end";
                return Ok(Err(Fault::other(words)));
            }
            for piece in bytes.chunks(PIECE) {
                self.go()?;
                let written = to.lock().write(part, *at, piece);
                if let Err(fault) = written {
                    return Ok(Err(fault));
                }
                *at += piece.len() as u64;
                self.job.state().done += piece.len() as u64;
                self.poke();
            }
        }
    }

    /// Gives `from` the name `path` there. What it takes the place of goes only when it stands there.
    fn put(&self, from: &[u8], path: &[u8], over: bool) -> Done<()> {
        let mut to = self.to.as_ref().unwrap().lock();
        if !over {
            return to.rename(from, path);
        }
        let mut aside = Err(Fault::other("there are too many beginnings of it"));
        let mut old = Vec::new();
        for number in 1..100 {
            old = [path, format!(".xiu-old{number}").as_bytes()].concat();
            aside = to.rename(path, &old);
            if !matches!(&aside, Err(fault) if fault.why == Why::Exists) {
                break;
            }
        }
        aside?;
        if let Err(fault) = to.rename(from, path) {
            to.rename(&old, path)?;
            return Err(fault);
        }
        to.delete(&old, false)
    }

    /// For good, with all that is in it. A link goes itself, never what it leads to.
    fn delete(&self, item: &[u8], deep: usize) -> Whole {
        self.now(item)?;
        if split(item).is_none() {
            self.tell(item, "a whole disk is not deleted");
            return Ok(false);
        }
        let facts = self.from.lock().facts(item);
        let Some(facts) = self.check(item, facts)? else {
            return Ok(false);
        };
        if deep == 0 && self.grew(item, &facts) {
            return Ok(false);
        }
        let mut whole = deep <= DEEP;
        // Some FTP servers call a link to a folder a folder. As a file a link goes, and a folder does not.
        if facts.kind == Kind::Folder && self.from.at.not_secret() {
            let gone = self.from.lock().delete(item, false);
            match gone {
                Ok(()) => {
                    self.job.state().files += 1;
                    return Ok(true);
                }
                Err(fault) if fault.why == Why::Lost => return Err(Halt::Lost(fault)),
                Err(_) => {}
            }
        }
        if facts.kind == Kind::Folder {
            let Some(inside) = self.list(item)?.filter(|_| whole) else {
                return Ok(false);
            };
            for entry in inside {
                // `..` in a list would delete the folder above.
                if !is_real(&entry) {
                    self.tell(&entry.name, "its name leads out of the folder");
                    whole = false;
                    continue;
                }
                whole &= self.delete(&join(item, &entry.name), deep + 1)?;
            }
        }
        if !whole {
            return Ok(false);
        }
        let gone = self.from.lock().delete(item, facts.kind == Kind::Folder);
        let gone = self.check(item, gone)?.is_some();
        let mut state = self.job.state();
        state.files += usize::from(gone);
        state.done = state.done.saturating_add(facts.size.unwrap_or(0));
        Ok(gone)
    }
}

/// So many things of one folder are taken at most.
pub(crate) const MOST: usize = 1_000_000;

fn is_real(entry: &Entry) -> bool {
    super::names::is_step(&entry.name)
}

struct Made {
    whole: bool,
    /// Where it is, and whether it only got another name.
    at: Option<(Vec<u8>, bool)>,
}

impl Made {
    fn none() -> Self {
        Self {
            whole: false,
            at: None,
        }
    }
}

#[path = "pack.rs"]
mod pack;

#[cfg(test)]
#[path = "jobs_tests.rs"]
mod tests;
