//! The right side of the row of tabs, and the names of the programs in it. At the right stand the blocks of small
//! plug-ins: each has a name, says how often it may look at the machine, and shows a few texts or bars, with
//! colours by their role and a rank that says what gives way first when the row is short of room. The setting of
//! the row is a list of their names in their order.
//!
//! Nothing here looks on the window's own thread. One thread looks beside it, at most once a second and only while
//! the row is seen, and wakes the window only when something that the row shows has changed. All that a look may
//! ask is one small interface, [`Machine`], so tests give the clock, the host, the load and the programs.

use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, Weak};
use std::time::Duration;

use crate::os::graphics;
use xiu_pty::session::Session;
use xiu_render::{Card, CardId, Ground, Ink, RowBlock, RowItem, RowLook, Shown};

/// The names of the programs in the tabs are looked for this often, in milliseconds, and nothing more often.
const SECOND: u64 = 1000;
/// The bars of a load: one for each of its last looks.
const BARS: usize = 16;
/// A share of the processors or of the graphics card, which cannot pass 100, is at its limit from here.
const NEARLY_ALL: f64 = 95.;

/// Local time, to the minute.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Clock {
    pub year: i64,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
}

impl Clock {
    /// `unix_secs` shown `offset` seconds east of UTC.
    pub(crate) fn at(unix_secs: i64, offset: i32) -> Self {
        let local = unix_secs + i64::from(offset);
        let (year, month, day) = xiu_core::stamp::civil_from_days(local.div_euclid(86_400));
        let of_day = local.rem_euclid(86_400) as u32;
        Self {
            year,
            month,
            day,
            hour: of_day / 3600,
            minute: of_day % 3600 / 60,
        }
    }
}

/// The processors' time since the system started, all in one unit: the whole of it and the part that was not idle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Counters {
    pub busy: u64,
    pub total: u64,
    pub processors: u32,
}

/// A tab whose program is looked for: the process that the tab started.
#[derive(Clone)]
pub(crate) struct Watch {
    pub id: u64,
    pub pid: u32,
    pub session: Weak<Session>,
}

impl PartialEq for Watch {
    fn eq(&self, other: &Self) -> bool {
        (self.id, self.pid) == (other.id, other.pid) && self.session.ptr_eq(&other.session)
    }
}

/// What the row may ask of the machine.
pub(crate) trait Machine: Send {
    fn clock(&mut self) -> Clock;
    /// This computer's name.
    fn host(&mut self) -> String;
    fn counters(&mut self) -> Option<Counters>;
    /// The system's own load over 1, 5 and 15 minutes, where it keeps one.
    fn averages(&mut self) -> Option<[f64; 3]>;
    /// What the graphics card `card` did, and no other. None where the system does not say it.
    fn graphics(&mut self, card: &CardId) -> Option<graphics::Reading>;
    /// The name of the program that runs in a tab now.
    fn program(&mut self, tab: &Watch) -> Option<String>;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Show {
    Text(String),
    /// Narrow bars, the oldest first: each its height in percent and its colour.
    Bars(Vec<(u8, Ink)>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Item {
    pub show: Show,
    pub ink: Ink,
    pub bold: bool,
    /// What has the lowest rank at the right goes first when the row is short of room.
    pub rank: u8,
}

impl Item {
    fn text(text: String, ink: Ink, bold: bool, rank: u8) -> Self {
        Self {
            show: Show::Text(text),
            ink,
            bold,
            rank,
        }
    }

    pub(crate) fn drawn(&self) -> RowItem<'_> {
        RowItem {
            shown: match &self.show {
                Show::Text(text) => Shown::Text(text),
                Show::Bars(bars) => Shown::Bars(bars),
            },
            ink: self.ink,
            bold: self.bold,
            rank: self.rank,
        }
    }
}

/// What one plug-in shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Block {
    pub plugin: &'static str,
    pub ground: Ground,
    pub items: Vec<Item>,
    /// What it says in words when the pointer rests on it; empty when it has nothing to add.
    pub hint: String,
}

/// A plug-in of the row: one block at its right.
pub(crate) trait Plugin: Send {
    /// The name that the setting lists it by.
    fn name(&self) -> &'static str;
    /// The least milliseconds between two of its looks.
    fn every(&self) -> u64;
    /// Looks at the machine at `now`, in milliseconds on the window's clock, and says what it shows.
    fn look(&mut self, machine: &mut dyn Machine, now: u64) -> Block;
    /// The graphics card that draws the window now. Whether that changes what the plug-in shows, so that it looks
    /// again at once.
    fn drawn_by(&mut self, _: Option<&Arc<Card>>) -> bool {
        false
    }
}

/// Every plug-in that this Xiu has, in the order of a row that was never set. One line here is all that a new
/// one needs.
const PLUGINS: [fn() -> Box<dyn Plugin>; 5] = [
    || Box::<Load>::default(),
    || Box::<Gpu>::default(),
    || Box::new(Date),
    || Box::new(Time),
    || Box::new(Host),
];

/// The names that the setting may list.
pub(crate) fn names() -> Vec<&'static str> {
    PLUGINS.iter().map(|make| make().name()).collect()
}

/// The row's sets of colours by name. The first is the one that Xiu comes with.
pub(crate) const COLOURS: [(&str, RowLook); 2] =
    [("classic", RowLook::Classic), ("vivid", RowLook::Vivid)];

/// The shares that the last looks measured, in percent, the oldest first.
#[derive(Default)]
struct Samples(VecDeque<u8>);

impl Samples {
    fn push(&mut self, share: f64) {
        if self.0.len() == BARS {
            self.0.pop_front();
        }
        self.0.push_back((share * 100.).round() as u8);
    }

    /// Bars in the colours of their heights, for as many looks as there can be. None before the first.
    fn bars(&self, ink: Ink, rank: u8) -> Option<Item> {
        if self.0.is_empty() {
            return None;
        }
        let quiet = std::iter::repeat_n(0, BARS - self.0.len());
        let bars = quiet
            .chain(self.0.iter().copied())
            .map(|percent| (percent, Ink::heat(percent.into(), NEARLY_ALL)))
            .collect();
        Some(Item {
            show: Show::Bars(bars),
            ink,
            bold: false,
            rank,
        })
    }
}

/// The load: bars for the share of the processors that was busy between its last looks, that share now, and three
/// numbers. Those are the system's own where it keeps them (Linux). Elsewhere they are the number of busy
/// processors, averaged here over 1, 5 and 15 minutes as a system does it, from the first look on.
#[derive(Default)]
struct Load {
    last: Option<(Counters, u64)>,
    samples: Samples,
    share: Option<f64>,
    own: Option<[f64; 3]>,
}

impl Load {
    const NAME: &'static str = "load";
}

/// The three averages `ms` later, with `busy` processors busy in between: each moves towards that number, the
/// first quickly and the last slowly. The first measurement is all three.
pub(crate) fn averaged(before: Option<[f64; 3]>, busy: f64, ms: u64) -> [f64; 3] {
    let Some(before) = before else {
        return [busy; 3];
    };
    let secs = ms as f64 / 1000.;
    let periods = [60., 300., 900.];
    std::array::from_fn(|i| {
        let kept = (-secs / periods[i]).exp();
        before[i] * kept + busy * (1. - kept)
    })
}

/// The share of the processors' time that was busy between two readings, 0 to 1. None when no time passed or a
/// counter ran backwards.
pub(crate) fn share(before: Counters, now: Counters) -> Option<f64> {
    let total = now.total.checked_sub(before.total).filter(|&t| t > 0)?;
    let busy = now.busy.checked_sub(before.busy)?;
    Some((busy as f64 / total as f64).clamp(0., 1.))
}

impl Plugin for Load {
    fn name(&self) -> &'static str {
        Self::NAME
    }

    fn every(&self) -> u64 {
        5 * SECOND
    }

    fn look(&mut self, machine: &mut dyn Machine, now: u64) -> Block {
        let counters = machine.counters();
        let system = machine.averages();
        if let (Some(read), Some((before, at))) = (counters, self.last)
            && let Some(share) = share(before, read)
        {
            self.share = Some(share);
            self.samples.push(share);
            let busy = share * f64::from(read.processors);
            self.own = Some(averaged(self.own, busy, now.saturating_sub(at)));
        }
        if let Some(read) = counters {
            self.last = Some((read, now));
        }
        let processors = f64::from(counters.map_or(1, |c| c.processors.max(1)));
        // The system's own numbers can pass the number of processors, the others cannot.
        let heat = match (system, self.own, self.share) {
            (Some(load), _, _) => Ink::heat(load[0] / processors * 100., 100.),
            (None, Some(load), _) => Ink::heat(load[0] / processors * 100., NEARLY_ALL),
            (None, None, share) => Ink::heat(share.unwrap_or(0.) * 100., NEARLY_ALL),
        };
        let mut items = Vec::from_iter(self.samples.bars(heat, 3));
        let mut hint = String::new();
        if let Some(share) = self.share {
            let text = format!("{:.1}%", share * 100.);
            hint = format!("Processors  ·  {text} busy");
            items.insert(0, Item::text("CPU".into(), Ink::Quiet, false, 4));
            items.push(Item::text(text, heat, false, 4));
        }
        if let Some([one, five, fifteen]) = system.or(self.own) {
            let text = format!("{one:.2} {five:.2} {fifteen:.2}");
            items.push(Item::text(text, heat, false, 2));
        }
        Block {
            plugin: Self::NAME,
            ground: Ground::Well,
            items,
            hint,
        }
    }
}

/// The load of the graphics card that draws Xiu, as [`Load`] shows that of the processors: bars and the share now. It
/// gives way before anything of the load. Without a figure it shows nothing, and the hint of the load says so.
#[derive(Default)]
struct Gpu {
    card: Option<Arc<Card>>,
    last: Option<graphics::Reading>,
    samples: Samples,
}

impl Gpu {
    const NAME: &'static str = "gpu";
    /// For the hint of the load.
    const NO_FIGURE: &'static str = "The load of the graphics card is not known here";
}

impl Plugin for Gpu {
    fn name(&self) -> &'static str {
        Self::NAME
    }

    fn every(&self) -> u64 {
        5 * SECOND
    }

    /// What was measured on one card says nothing of another.
    fn drawn_by(&mut self, card: Option<&Arc<Card>>) -> bool {
        let other = self.card.as_ref() != card;
        if other {
            *self = Self {
                card: card.cloned(),
                ..Self::default()
            };
        }
        other
    }

    fn look(&mut self, machine: &mut dyn Machine, _: u64) -> Block {
        let mut block = Block {
            plugin: Self::NAME,
            ground: Ground::Card,
            items: Vec::new(),
            hint: String::new(),
        };
        let card = self.card.clone();
        let read = card.and_then(|card| Some((machine.graphics(&card.id)?, card)));
        let Some((read, card)) = read else {
            // Bars from before a gap would stand beside those from after it as if there was none.
            (self.last, self.samples) = Default::default();
            block.hint = Self::NO_FIGURE.into();
            return block;
        };
        let load = graphics::load(self.last.as_ref(), &read);
        self.last = Some(read);
        let Some((share, own)) = load else {
            return block;
        };
        self.samples.push(share);
        let heat = Ink::heat(share * 100., NEARLY_ALL);
        let text = format!("{:.1}%", share * 100.);
        block.hint = format!("{}  ·  {text} busy", card.name);
        if let Some(own) = own {
            block.hint += &format!("  ·  {:.1}% by Xiu", own * 100.);
        }
        let name = Item::text("GPU".into(), Ink::Quiet, false, 1);
        block.items.push(name);
        block.items.extend(self.samples.bars(heat, 0));
        block.items.push(Item::text(text, heat, false, 1));
        block
    }
}

struct Date;

impl Date {
    const NAME: &'static str = "date";
}

impl Plugin for Date {
    fn name(&self) -> &'static str {
        Self::NAME
    }

    fn every(&self) -> u64 {
        SECOND
    }

    fn look(&mut self, machine: &mut dyn Machine, _: u64) -> Block {
        let Clock {
            year, month, day, ..
        } = machine.clock();
        let text = format!("{year:04}-{month:02}-{day:02}");
        Block {
            plugin: Self::NAME,
            ground: Ground::Slab,
            items: vec![Item::text(text, Ink::Quiet, false, 5)],
            hint: String::new(),
        }
    }
}

struct Time;

impl Time {
    const NAME: &'static str = "time";
}

impl Plugin for Time {
    fn name(&self) -> &'static str {
        Self::NAME
    }

    fn every(&self) -> u64 {
        SECOND
    }

    fn look(&mut self, machine: &mut dyn Machine, _: u64) -> Block {
        let Clock { hour, minute, .. } = machine.clock();
        let text = format!("{hour:02}:{minute:02}");
        Block {
            plugin: Self::NAME,
            ground: Ground::Slab,
            items: vec![Item::text(text, Ink::Bright, true, 6)],
            hint: String::new(),
        }
    }
}

struct Host;

impl Host {
    pub(crate) const NAME: &'static str = "host";
    const RANK: u8 = 7;

    fn block(name: &str, ground: Ground) -> Block {
        Block {
            plugin: Self::NAME,
            ground,
            items: vec![Item::text(name.into(), Ink::Bright, true, Self::RANK)],
            hint: String::new(),
        }
    }
}

impl Plugin for Host {
    fn name(&self) -> &'static str {
        Self::NAME
    }

    fn every(&self) -> u64 {
        60 * SECOND
    }

    fn look(&mut self, machine: &mut dyn Machine, _: u64) -> Block {
        Self::block(short_host(&machine.host()), Ground::Tag)
    }
}

/// A computer's name without its domain. An address in numbers is kept whole.
pub(crate) fn short_host(name: &str) -> &str {
    let name = name.trim();
    if name.parse::<std::net::IpAddr>().is_ok() {
        return name;
    }
    name.split('.').next().unwrap_or(name)
}

/// Of the address of another computer the part that names it, `user@host` or `host`, and the host alone.
pub(crate) fn remote_names(url: &str) -> Option<(&str, &str)> {
    let mut far = [
        "ssh://",
        "sftp://",
        "sshfs://",
        "ftp://",
        "telnet://",
        "smb://",
    ]
    .iter();
    let rest = far.find_map(|scheme| url.strip_prefix(scheme))?;
    let rest = rest.split(['/', '?', '#']).next()?;
    let at = rest.rfind('@').map_or(0, |at| at + 1);
    let host = &rest[at..];
    let end = match host.strip_prefix('[') {
        // an IPv6 address stands in brackets, with its colons
        Some(inside) => inside.find(']').map_or(host.len(), |end| end + 2),
        None => host.find(':').unwrap_or(host.len()),
    };
    let whole = &rest[..at + end];
    let host = host[..end].trim_matches(['[', ']']);
    (!host.is_empty()).then_some((whole, host))
}

/// Whether a program of this name carries the tab to another computer.
pub(crate) fn goes_elsewhere(program: &str) -> bool {
    let name = xiu_pty::running::program_name(program);
    ["ssh", "mosh", "mosh-client"]
        .iter()
        .any(|far| name.eq_ignore_ascii_case(far))
}

/// The blocks as the row shows them: those of the plug-ins that are set, in the order of the setting. While the
/// selected tab is on another computer whose name its address gives, the host's block shows that name, on the
/// ground of such a tab.
fn placed(blocks: &[Block], plugins: &[String], remote: Option<&str>) -> Vec<Block> {
    let set = plugins.iter().filter_map(|name| {
        let block = blocks.iter().find(|block| block.plugin == name)?;
        Some(match remote {
            Some(name) if block.plugin == Host::NAME => {
                Host::block(short_host(name), Ground::Remote)
            }
            _ => block.clone(),
        })
    });
    set.collect()
}

/// What the looks found.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Facts {
    /// The plug-ins' blocks.
    pub blocks: Vec<Block>,
    /// Each tab that was looked at, with the program that was found in it, if any was.
    pub programs: Vec<(u64, Option<String>)>,
}

impl Facts {
    /// What of this the row shows: the programs, and of the blocks what the row has room for. The room is laid
    /// out as the row itself does it, so what gives way here gives way there. A hint is no part of it: it is seldom
    /// on the screen, and takes its words from the last look whenever it is drawn.
    fn shown(&self, wanted: &Wanted) -> Facts {
        let mut blocks = match wanted.room {
            Some(_) => placed(&self.blocks, &wanted.plugins, wanted.remote.as_deref()),
            None => Vec::new(),
        };
        let items: Vec<Vec<RowItem<'_>>> = blocks
            .iter()
            .map(|block| block.items.iter().map(Item::drawn).collect())
            .collect();
        let drawn: Vec<RowBlock<'_>> = blocks
            .iter()
            .zip(&items)
            .map(|(block, items)| RowBlock {
                ground: block.ground,
                items,
            })
            .collect();
        let floor = xiu_render::right_floor(&drawn, wanted.room.unwrap_or(0));
        for block in &mut blocks {
            block.hint.clear();
            block
                .items
                .retain(|item| floor.is_some_and(|floor| item.rank >= floor));
        }
        Facts {
            blocks,
            programs: self.programs.clone(),
        }
    }
}

/// What the window wants looked at, and what the row can show of it.
#[derive(Clone, Default, PartialEq)]
pub(crate) struct Wanted {
    /// The plug-ins of the setting.
    pub plugins: Vec<String>,
    /// The tabs that stand in the row and whose program Xiu can see.
    pub tabs: Vec<Watch>,
    /// The cells that the tabs leave to the right side, or none of it.
    pub room: Option<u32>,
    /// The other computer's name, while the selected tab's address gives one.
    pub remote: Option<String>,
    /// The graphics card that draws the window, where the graphics library names it.
    pub card: Option<Arc<Card>>,
    /// Whether the row is on the screen at all.
    pub seen: bool,
}

impl Wanted {
    fn anything(&self) -> bool {
        self.seen && (!self.plugins.is_empty() || !self.tabs.is_empty())
    }
}

struct Due {
    plugin: Box<dyn Plugin>,
    at: u64,
    block: Option<Block>,
}

/// The looks and when each is due again.
pub(crate) struct Looker {
    plugins: Vec<Due>,
    card: Option<Arc<Card>>,
    programs: Vec<(u64, Option<String>)>,
    programs_at: u64,
}

impl Looker {
    /// Names that no plug-in has are passed over: the setting refuses them before.
    pub(crate) fn new(plugins: &[String]) -> Self {
        let mut looker = Self {
            plugins: Vec::new(),
            card: None,
            programs: Vec::new(),
            programs_at: 0,
        };
        looker.set(plugins);
        looker
    }

    /// The plug-ins that look from now on. One that stays keeps what it knows, as the load its last readings.
    fn set(&mut self, plugins: &[String]) {
        let mut before = std::mem::take(&mut self.plugins);
        for name in plugins {
            let kept = before.iter().position(|due| due.plugin.name() == name);
            let made = || {
                let plugin = PLUGINS.iter().map(|make| make());
                Some(Due {
                    plugin: plugin.into_iter().find(|p| p.name() == name)?,
                    at: 0,
                    block: None,
                })
            };
            if let Some(due) = kept.map(|at| before.swap_remove(at)).or_else(made) {
                self.plugins.push(due);
            }
        }
        self.tell_card();
    }

    /// A plug-in that shows something of the card that draws the window looks at once when that is another one.
    fn tell_card(&mut self) {
        for due in &mut self.plugins {
            if due.plugin.drawn_by(self.card.as_ref()) {
                due.at = 0;
            }
        }
    }

    /// Every look that is due at `now`. Returns when the next one is.
    fn step(&mut self, now: u64, machine: &mut dyn Machine, tabs: &[Watch]) -> u64 {
        for due in &mut self.plugins {
            if now >= due.at {
                due.block = Some(due.plugin.look(machine, now));
                due.at = now + due.plugin.every().max(SECOND);
            }
        }
        if now >= self.programs_at {
            self.programs = tabs
                .iter()
                .map(|tab| (tab.id, machine.program(tab)))
                .collect();
            self.programs_at = now + SECOND;
        }
        let next = self.plugins.iter().map(|due| due.at);
        next.chain([self.programs_at]).min().unwrap_or(now + SECOND)
    }

    fn facts(&self) -> Facts {
        let blocks = self.plugins.iter().filter_map(|d| d.block.clone());
        let mut blocks: Vec<Block> = blocks.collect();
        // A block that shows nothing cannot be pointed at: the load beside it says why.
        let no_figure = |b: &Block| b.plugin == Gpu::NAME && b.hint == Gpu::NO_FIGURE;
        if blocks.iter().any(no_figure)
            && let Some(load) = blocks.iter_mut().find(|b| b.plugin == Load::NAME)
        {
            if !load.hint.is_empty() {
                load.hint += "  ·  ";
            }
            load.hint += Gpu::NO_FIGURE;
        }
        Facts {
            blocks,
            programs: self.programs.clone(),
        }
    }

    /// One round of the thread, without its waiting: what is known now, whether the window has to draw, and when
    /// the next look is due. The window draws only when something that the row shows is not what it showed.
    pub(crate) fn turn(
        &mut self,
        now: u64,
        machine: &mut dyn Machine,
        wanted: &Wanted,
        shown: &mut Facts,
    ) -> (Facts, bool, u64) {
        if self.card != wanted.card {
            self.card.clone_from(&wanted.card);
            self.tell_card();
        }
        let next = self.step(now, machine, &wanted.tabs);
        let facts = self.facts();
        let view = facts.shown(wanted);
        let draw = view != *shown;
        if draw {
            *shown = view;
        }
        (facts, draw, next)
    }
}

#[derive(Default)]
struct State {
    wanted: Wanted,
    news: bool,
    facts: Arc<Facts>,
    stop: bool,
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    told: Condvar,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// The thread's whole work. It holds the lock only to take what is wanted and to leave what it found, never
/// during a look.
fn work(shared: &Shared, mut machine: Box<dyn Machine>, now: impl Fn() -> u64, wake: impl Fn()) {
    let mut looker = Looker::new(&[]);
    let mut plugins = Vec::new();
    let mut shown = Facts::default();
    // To open the counters of a card takes the system half a second the first time. The rest of the row does not wait
    // for that: the first round is without the card, and the next follows at once.
    let mut with_card = false;
    let mut state = shared.lock();
    loop {
        // No look while the row is not on the screen or shows nothing of this.
        while !state.stop && !state.wanted.anything() {
            state = shared.told.wait(state).unwrap_or_else(|e| e.into_inner());
        }
        if state.stop {
            return;
        }
        let mut wanted = state.wanted.clone();
        state.news = false;
        if !std::mem::replace(&mut with_card, true) {
            state.news = wanted.card.take().is_some();
        }
        drop(state);
        if wanted.plugins != plugins {
            plugins.clone_from(&wanted.plugins);
            looker.set(&plugins);
        }
        let (facts, draw, next) = looker.turn(now(), machine.as_mut(), &wanted, &mut shown);
        shared.lock().facts = Arc::new(facts);
        if draw {
            wake();
        }
        let wait = Duration::from_millis(next.saturating_sub(now()).clamp(50, 60 * SECOND));
        let (held, _) = shared
            .told
            .wait_timeout_while(shared.lock(), wait, |s| !s.stop && !s.news)
            .unwrap_or_else(|e| e.into_inner());
        state = held;
    }
}

/// The window's side of the row: the setting, and what the looks found last.
pub(crate) struct Row {
    look: RowLook,
    plugins: Vec<String>,
    card: Option<Arc<Card>>,
    facts: Arc<Facts>,
    shared: Arc<Shared>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Default for Row {
    fn default() -> Self {
        Self {
            look: RowLook::default(),
            plugins: names().into_iter().map(String::from).collect(),
            card: None,
            facts: Arc::default(),
            shared: Arc::default(),
            thread: None,
        }
    }
}

impl Row {
    /// Starts the thread that looks. Without it the row shows what it is given and the tabs their shells.
    pub(crate) fn start(
        &mut self,
        machine: Box<dyn Machine>,
        now: impl Fn() -> u64 + Send + 'static,
        wake: impl Fn() + Send + 'static,
    ) {
        if self.thread.is_some() {
            return;
        }
        let shared = self.shared.clone();
        let thread = std::thread::Builder::new().name("xiu-row".into());
        match thread.spawn(move || work(&shared, machine, now, wake)) {
            Ok(thread) => self.thread = Some(thread),
            Err(e) => log::warn!("the row of tabs shows no programs and no right side: {e}"),
        }
    }

    /// The row's set of colours.
    pub(crate) fn look(&self) -> RowLook {
        self.look
    }

    /// The setting: the plug-ins at the right in their order, and the set of colours by its name.
    pub(crate) fn set(&mut self, plugins: &[String], colours: &str) {
        if let Some((_, look)) = COLOURS.iter().find(|(name, _)| *name == colours) {
            self.look = *look;
        }
        if self.plugins != plugins {
            self.plugins = plugins.to_vec();
        }
    }

    /// The graphics card of the renderer that the window has now.
    pub(crate) fn drawn_by(&mut self, card: Option<Card>) {
        self.card = card.map(Arc::new);
    }

    /// Takes what the looks found, and tells the thread what the row shows now: the tabs in it, the cells that
    /// they leave to the right side, and the other computer's name while the selected tab is there.
    pub(crate) fn sync(
        &mut self,
        tabs: Vec<Watch>,
        room: Option<u32>,
        remote: Option<&str>,
        seen: bool,
    ) -> Arc<Facts> {
        let wanted = Wanted {
            plugins: self.plugins.clone(),
            tabs,
            room,
            remote: remote.map(str::to_owned),
            card: self.card.clone(),
            seen,
        };
        let mut state = self.shared.lock();
        self.facts = state.facts.clone();
        if state.wanted != wanted {
            state.wanted = wanted;
            state.news = true;
            self.shared.told.notify_all();
        }
        self.facts.clone()
    }

    /// The blocks for a frame: those of the setting as it is now, whatever the looks have caught up with.
    pub(crate) fn blocks(&self, remote: Option<&str>) -> Vec<Block> {
        placed(&self.facts.blocks, &self.plugins, remote)
    }

    #[cfg(test)]
    pub(crate) fn plugins(&self) -> &[String] {
        &self.plugins
    }

    /// What the thread was told last.
    #[cfg(test)]
    pub(crate) fn told(&self) -> Wanted {
        self.shared.lock().wanted.clone()
    }

    #[cfg(test)]
    pub(crate) fn give(&mut self, facts: Facts) {
        self.facts = Arc::new(facts);
        self.shared.lock().facts = self.facts.clone();
    }
}

impl Drop for Row {
    fn drop(&mut self) {
        self.shared.lock().stop = true;
        self.shared.told.notify_all();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// The program in the foreground of the terminal of the shell `pid`, from the lines that `read` gives for a
/// process: the leader of the terminal's foreground process group, while it belongs to the shell's session.
#[cfg(any(target_os = "linux", test))]
pub(crate) fn foreground_program(
    pid: u32,
    read: impl Fn(u32) -> std::io::Result<Vec<u8>>,
) -> Option<String> {
    let shell = xiu_pty::procs::stat_of(&read(pid).ok()?)?;
    let group = u32::try_from(shell.tpgid).ok().filter(|&g| g > 0)?;
    if group == pid {
        return Some(shell.comm);
    }
    let leader = xiu_pty::procs::stat_of(&read(group).ok()?)?;
    (leader.session == shell.session).then_some(leader.comm)
}

/// The program that a person would say runs in a Windows tab now, from the names of the tab's processes in the
/// order the system lists them, taken to be the order they started in. Windows does not say which of them has the
/// terminal. So: a program that goes to another computer, if one is there, since that is what must not be missed;
/// else the last that is not a shell, since a shell waits for what it started; else the last shell, since a shell
/// started in a shell is the one that listens. What a program starts for itself (`parent` tells who started whom)
/// is not what the person started, however new it is, and neither are Windows' own console host and the helpers that
/// a shell keeps ready. Processes whose name could not be read are passed over.
#[cfg(any(windows, test))]
pub(crate) fn job_program(
    running: &[xiu_pty::Proc],
    parent: impl Fn(u32) -> Option<u32>,
) -> Option<&str> {
    use xiu_pty::running::{is_shell, program_name};
    let names = || {
        let names = running.iter().map(|p| p.name.as_str());
        names.filter(|name| !name.is_empty())
    };
    let far = names().find(|name| goes_elsewhere(name));
    let of = |pid: u32| running.iter().find(|p| p.pid == pid);
    let host = |name: &str| {
        ["conhost", "openconsole"].contains(&program_name(name).to_ascii_lowercase().as_str())
    };
    // Below another program of the tab. Not further up than the tab has processes: a number may be used again.
    let below = |pid: u32| {
        let above = std::iter::successors(Some(pid), |&pid| parent(pid));
        let mut above = above.skip(1).take(running.len()).map_while(of);
        above.any(|p| p.pid != pid && !p.name.is_empty() && !is_shell(&p.name))
    };
    let last = |shell: bool| {
        let own = |p: &&xiu_pty::Proc| {
            let named = !p.name.is_empty() && !p.idle_helper && !host(&p.name);
            named && is_shell(&p.name) == shell && !below(p.pid)
        };
        running.iter().rfind(own).map(|p| p.name.as_str())
    };
    far.or_else(|| last(false))
        .or_else(|| last(true))
        .map(program_name)
}

/// Who started each process of this machine; none where Windows does not say.
#[cfg(windows)]
fn parents() -> std::collections::HashMap<u32, u32> {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };
    let mut parents = std::collections::HashMap::new();
    // SAFETY: no pointer is given; the handle is closed below.
    let list = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if list == INVALID_HANDLE_VALUE {
        return parents;
    }
    // SAFETY: zeros are a valid value of this plain structure.
    let mut entry: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
    entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
    // SAFETY: the list is open, and `entry` has the size it says.
    let mut more = unsafe { Process32FirstW(list, &mut entry) };
    while more != 0 {
        parents.insert(entry.th32ProcessID, entry.th32ParentProcessID);
        // SAFETY: as above.
        more = unsafe { Process32NextW(list, &mut entry) };
    }
    // SAFETY: the list is open and not used after this.
    unsafe { CloseHandle(list) };
    parents
}

/// `/proc/stat`: the first line sums all processors (user, nice, system, idle, iowait, irq, softirq, steal; guest
/// time is in user already), and one line follows for each processor.
#[cfg(any(target_os = "linux", test))]
pub(crate) fn proc_stat(text: &str) -> Option<Counters> {
    let all = text.lines().next()?.strip_prefix("cpu ")?;
    let times: Vec<u64> = all
        .split_whitespace()
        .take(8)
        .map(|field| field.parse().ok())
        .collect::<Option<_>>()?;
    let idle = *times.get(3)? + times.get(4).copied().unwrap_or(0);
    let total: u64 = times.iter().sum();
    let processors = text
        .lines()
        .filter(|l| {
            l.strip_prefix("cpu")
                .is_some_and(|n| n.starts_with(|c: char| c.is_ascii_digit()))
        })
        .count();
    Some(Counters {
        busy: total.checked_sub(idle)?,
        total,
        processors: processors.max(1) as u32,
    })
}

/// `/proc/loadavg`: its first three numbers.
#[cfg(any(target_os = "linux", test))]
pub(crate) fn proc_loadavg(text: &str) -> Option<[f64; 3]> {
    let mut numbers = text.split_whitespace().map(|n| n.parse::<f64>().ok());
    let load = [numbers.next()??, numbers.next()??, numbers.next()??];
    load.iter()
        .all(|n| n.is_finite() && *n >= 0.)
        .then_some(load)
}

/// This machine.
#[derive(Default)]
pub(crate) struct System {
    graphics: graphics::Reader,
}

impl Machine for System {
    fn clock(&mut self) -> Clock {
        let secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(0));
        Clock::at(secs, xiu_core::stamp::local_offset(secs))
    }

    #[cfg(target_os = "linux")]
    fn host(&mut self) -> String {
        std::fs::read_to_string("/proc/sys/kernel/hostname").unwrap_or_default()
    }

    #[cfg(not(target_os = "linux"))]
    fn host(&mut self) -> String {
        std::env::var("COMPUTERNAME").unwrap_or_default()
    }

    #[cfg(target_os = "linux")]
    fn counters(&mut self) -> Option<Counters> {
        proc_stat(&std::fs::read_to_string("/proc/stat").ok()?)
    }

    #[cfg(windows)]
    fn counters(&mut self) -> Option<Counters> {
        use windows_sys::Win32::Foundation::FILETIME;
        use windows_sys::Win32::System::Threading::GetSystemTimes;
        let zero = FILETIME {
            dwLowDateTime: 0,
            dwHighDateTime: 0,
        };
        let (mut idle, mut kernel, mut user) = (zero, zero, zero);
        // SAFETY: the three pointers are valid for the call, which only writes to them.
        if unsafe { GetSystemTimes(&mut idle, &mut kernel, &mut user) } == 0 {
            return None;
        }
        let ticks = |t: FILETIME| u64::from(t.dwHighDateTime) << 32 | u64::from(t.dwLowDateTime);
        // The kernel's time holds the idle time.
        let total = ticks(kernel).checked_add(ticks(user))?;
        Some(Counters {
            busy: total.checked_sub(ticks(idle))?,
            total,
            processors: std::thread::available_parallelism().map_or(1, |n| n.get() as u32),
        })
    }

    #[cfg(not(any(target_os = "linux", windows)))]
    fn counters(&mut self) -> Option<Counters> {
        None
    }

    #[cfg(target_os = "linux")]
    fn averages(&mut self) -> Option<[f64; 3]> {
        proc_loadavg(&std::fs::read_to_string("/proc/loadavg").ok()?)
    }

    #[cfg(not(target_os = "linux"))]
    fn averages(&mut self) -> Option<[f64; 3]> {
        None
    }

    fn graphics(&mut self, card: &CardId) -> Option<graphics::Reading> {
        self.graphics.read(card)
    }

    fn program(&mut self, tab: &Watch) -> Option<String> {
        // A tab that is gone has no program, and its process id may be another's by now.
        let session = tab.session.upgrade()?;
        if session.is_closed() {
            return None;
        }
        #[cfg(target_os = "linux")]
        {
            foreground_program(tab.pid, |pid| std::fs::read(format!("/proc/{pid}/stat")))
        }
        #[cfg(windows)]
        {
            let running = session.running()?;
            let parents = parents();
            job_program(&running, |pid| parents.get(&pid).copied()).map(str::to_owned)
        }
        #[cfg(not(any(target_os = "linux", windows)))]
        {
            None
        }
    }
}

#[cfg(test)]
#[path = "row_tests.rs"]
mod tests;
