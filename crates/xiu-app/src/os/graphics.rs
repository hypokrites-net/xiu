//! What the system's own counters say of the graphics card that draws the window: how long each of its engines worked,
//! and for whom. The card is the one that the graphics library named, never one that only has its name or its place in
//! a list. On a system that says nothing of it there is no figure.

use std::collections::HashMap;

use xiu_render::CardId;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(any(windows, test))]
mod windows;

/// The time that one engine of the card has worked for one program, and the whole time in the same unit. Both only
/// grow, so two readings give a share.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Spent {
    pub who: u64,
    pub engine: u32,
    /// Whether that program is this Xiu.
    pub own: bool,
    pub busy: u64,
    pub whole: u64,
}

/// One look at the card.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Reading {
    /// The share of its time that the card worked, 0 to 1, where the driver says it itself.
    pub told: Option<f64>,
    /// The part of that which was Xiu's, where the driver says that too.
    pub told_own: Option<f64>,
    pub engines: Vec<Spent>,
}

/// The counters by program and engine. Windows can have two of one name, which belong together.
fn by_program(spent: &[Spent]) -> HashMap<(u64, u32), Spent> {
    let mut all: HashMap<(u64, u32), Spent> = HashMap::with_capacity(spent.len());
    for one in spent {
        all.entry((one.who, one.engine))
            .and_modify(|sum| sum.busy = sum.busy.saturating_add(one.busy))
            .or_insert_with(|| one.clone());
    }
    all
}

/// How busy the busiest engine was between two readings, 0 to 1, and Xiu's part of that. None when no engine is in
/// both, or no time passed.
fn busiest(before: &[Spent], now: &[Spent]) -> Option<(f64, f64)> {
    let known = by_program(before);
    let mut engines: HashMap<u32, (f64, f64)> = HashMap::new();
    for spent in by_program(now).values() {
        // Of a program that was not there before it is not known what it did since, and a counter that ran backwards
        // is another one's by now.
        let share = known.get(&(spent.who, spent.engine)).and_then(|before| {
            let whole = spent.whole.checked_sub(before.whole).filter(|&t| t > 0)?;
            Some(spent.busy.checked_sub(before.busy)? as f64 / whole as f64)
        });
        let Some(share) = share else { continue };
        let (all, own) = engines.entry(spent.engine).or_default();
        *all += share;
        *own += if spent.own { share } else { 0. };
    }
    let most = engines.into_values().max_by(|a, b| a.0.total_cmp(&b.0))?;
    Some((most.0.min(1.), most.1.min(1.)))
}

/// The load of the card now, 0 to 1, and Xiu's part of it where that is known. The driver's own figure needs no
/// reading before it.
pub(crate) fn load(before: Option<&Reading>, now: &Reading) -> Option<(f64, Option<f64>)> {
    let counted = before.and_then(|before| busiest(&before.engines, &now.engines));
    let Some(told) = now.told else {
        return counted.map(|(all, own)| (all, Some(own)));
    };
    let all = told.clamp(0., 1.);
    let own = now.told_own.or(counted.map(|(_, own)| own));
    Some((all, own.map(|own| own.clamp(0., all))))
}

/// Where the figures of one card come from.
pub(crate) trait Source: Sized {
    fn open(card: &CardId) -> Option<Self>;
    fn read(&mut self) -> Option<Reading>;
}

/// The looks at the card that draws the window, one card at a time.
pub(crate) struct Reader<S = System> {
    card: Option<CardId>,
    source: Option<S>,
    /// The looks that are left out after one that gave nothing.
    rest: u32,
}

impl<S> Default for Reader<S> {
    fn default() -> Self {
        Self {
            card: None,
            source: None,
            rest: 0,
        }
    }
}

impl<S: Source> Reader<S> {
    /// To open the counters costs more than to read them. Where they give nothing that is tried once a minute.
    const REST: u32 = 11;

    pub(crate) fn read(&mut self, card: &CardId) -> Option<Reading> {
        if self.card.as_ref() != Some(card) {
            *self = Self {
                card: Some(card.clone()),
                ..Self::default()
            };
        }
        if self.rest > 0 {
            self.rest -= 1;
            return None;
        }
        if self.source.is_none() {
            self.source = S::open(card);
        }
        let reading = self.source.as_mut().and_then(S::read);
        if reading.is_none() {
            self.source = None;
            self.rest = Self::REST;
        }
        reading
    }
}

#[cfg(target_os = "linux")]
pub(crate) use linux::Files as System;
#[cfg(windows)]
pub(crate) use windows::Counters as System;

/// A system whose counters Xiu does not know.
#[cfg(not(any(target_os = "linux", windows)))]
pub(crate) struct System;

#[cfg(not(any(target_os = "linux", windows)))]
impl Source for System {
    fn open(_: &CardId) -> Option<Self> {
        None
    }

    fn read(&mut self) -> Option<Reading> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    fn spent(who: u64, engine: u32, busy: u64, whole: u64) -> Spent {
        Spent {
            who,
            engine,
            own: who == 1,
            busy,
            whole,
        }
    }

    fn engines(list: &[Spent]) -> Reading {
        Reading {
            engines: list.to_vec(),
            ..Reading::default()
        }
    }

    fn close(got: Option<(f64, Option<f64>)>, all: f64, own: Option<f64>) {
        let (got_all, got_own) = got.expect("a load");
        assert!((got_all - all).abs() < 1e-9, "{got_all} is not {all}");
        assert_eq!(got_own.is_some(), own.is_some());
        let (got, own) = (got_own.unwrap_or(0.), own.unwrap_or(0.));
        assert!((got - own).abs() < 1e-9, "{got} is not {own}");
    }

    /// As the Task Manager has it: the programs on one engine add up, the engines do not.
    #[test]
    fn the_busiest_engine_is_the_load_of_the_card_and_xius_part_is_that_on_the_same_engine() {
        let before = engines(&[
            spent(1, 0, 100, 1000),
            spent(2, 0, 500, 1000),
            spent(1, 3, 0, 1000),
            spent(2, 3, 70, 1000),
        ]);
        // Engine 0: 100 of Xiu and 300 of another in 1000. Engine 3: 200 and nothing.
        let now = engines(&[
            spent(1, 0, 200, 2000),
            spent(2, 0, 800, 2000),
            spent(1, 3, 200, 2000),
            spent(2, 3, 70, 2000),
        ]);
        close(load(Some(&before), &now), 0.4, Some(0.1));
        // Idle is a figure too, and full does not pass the whole, however the counters were read.
        let later =
            |busy: u64| engines(&[spent(1, 0, 100 + busy, 2000), spent(2, 0, 500 + busy, 2000)]);
        close(load(Some(&before), &later(0)), 0., Some(0.));
        close(load(Some(&before), &later(1000)), 1., Some(1.));
    }

    /// Windows hands over two counters of one name now and then. Each compared with the other's last reading would be
    /// a load that nobody had.
    #[test]
    fn two_counters_of_one_program_on_one_engine_are_one() {
        let before = engines(&[spent(2, 0, 900, 1000), spent(2, 0, 100, 1000)]);
        let now = engines(&[spent(2, 0, 1000, 2000), spent(2, 0, 150, 2000)]);
        close(load(Some(&before), &now), 0.15, Some(0.));
    }

    /// Nothing is made up: what is in one reading only has no share yet.
    #[test]
    fn a_program_that_came_and_a_counter_that_ran_backwards_are_not_counted() {
        let before = engines(&[spent(1, 0, 100, 1000), spent(2, 0, 900, 1000)]);
        let now = engines(&[
            spent(1, 0, 150, 2000),
            spent(2, 0, 10, 2000),
            spent(9, 0, 5000, 2000),
        ]);
        close(load(Some(&before), &now), 0.05, Some(0.05));
        assert_eq!(load(None, &now), None, "one reading is no measurement");
        assert_eq!(load(Some(&now), &now), None, "no time passed");
        assert_eq!(load(Some(&before), &engines(&[])), None);
    }

    /// AMD's driver says the whole itself, and its counters only what each program did.
    #[test]
    fn a_figure_of_the_drivers_own_counts_at_once_and_xius_part_never_passes_it() {
        let told = |share, own, engines: &[Spent]| Reading {
            told: Some(share),
            told_own: own,
            engines: engines.to_vec(),
        };
        close(load(None, &told(0.42, None, &[])), 0.42, None);
        close(load(None, &told(0.42, Some(0.1), &[])), 0.42, Some(0.1));
        close(load(None, &told(7., Some(9.), &[])), 1., Some(1.));
        let before = told(0.9, None, &[spent(1, 0, 0, 1000)]);
        let now = told(0.2, None, &[spent(1, 0, 100, 2000)]);
        close(load(Some(&before), &now), 0.2, Some(0.1));
        let now = told(0.2, None, &[spent(1, 0, 500, 2000)]);
        close(load(Some(&before), &now), 0.2, Some(0.2));
    }

    thread_local! {
        /// The cards that were opened, and what the next reading of each is.
        static MADE: RefCell<(Vec<CardId>, HashMap<u64, f64>)> = RefCell::default();
    }

    struct Made(u64);

    impl Source for Made {
        fn open(card: &CardId) -> Option<Self> {
            MADE.with_borrow_mut(|made| made.0.push(card.clone()));
            match card {
                CardId::Luid(luid) => Some(Self(*luid)),
                CardId::Pci(_) => None,
            }
        }

        fn read(&mut self) -> Option<Reading> {
            let told = MADE.with_borrow(|made| made.1.get(&self.0).copied())?;
            Some(Reading {
                told: Some(told),
                ..Reading::default()
            })
        }
    }

    /// Of two cards only the one that draws is opened. Where there is nothing to read, opening it again at every look
    /// would cost more than the looks may.
    #[test]
    fn only_the_card_that_draws_is_read_and_a_counter_that_fails_is_tried_once_a_minute() {
        let give = |luid, share| MADE.with_borrow_mut(|made| made.1.insert(luid, share));
        let opened = || MADE.with_borrow(|made| made.0.len());
        let (one, two) = (CardId::Luid(1), CardId::Luid(2));
        give(1, 0.25);
        give(2, 0.75);
        let mut reader = Reader::<Made>::default();
        let mut told = |card: &CardId| reader.read(card).and_then(|r| r.told);
        assert_eq!((told(&one), told(&one)), (Some(0.25), Some(0.25)));
        assert_eq!(opened(), 1, "it stays open");
        assert_eq!((told(&two), opened()), (Some(0.75), 2));
        // It fails: one try, eleven looks without one, and the next finds it again.
        MADE.with_borrow_mut(|made| made.1.remove(&2));
        for _ in 0..12 {
            assert_eq!(told(&two), None);
        }
        assert_eq!(opened(), 2);
        give(2, 0.5);
        assert_eq!((told(&two), opened()), (Some(0.5), 3));
        // What failed on one card does not keep another waiting.
        assert_eq!(
            (told(&CardId::Pci("0000:01:00.0".into())), opened()),
            (None, 4)
        );
        assert_eq!((told(&one), opened()), (Some(0.25), 5));
    }

    /// The processor time of a look at this computer's own card, with its load. By hand:
    /// `cargo test --release -p xiu-app what_a_look_at_the_card_costs -- --ignored --nocapture`
    #[test]
    #[ignore = "a measurement, and it needs a graphics card"]
    fn what_a_look_at_the_card_costs() {
        const LOOKS: u32 = 400;
        let instance = wgpu::Instance::default();
        let adapters = pollster_free(instance.enumerate_adapters(wgpu::Backends::VULKAN));
        for adapter in adapters {
            let name = adapter.get_info().name;
            let Some(card) = xiu_render::Card::of(&adapter) else {
                println!("{name}: the graphics library does not say which card it is");
                continue;
            };
            let mut reader = Reader::<System>::default();
            let began = std::time::Instant::now();
            let first = reader.read(&card.id);
            println!("{name} {:?}: opened in {:?}", card.id, began.elapsed());
            let Some(first) = first else {
                println!("  no figure");
                continue;
            };
            let began = processor_time();
            for _ in 0..LOOKS {
                assert!(reader.read(&card.id).is_some());
            }
            let each = (processor_time() - began) / LOOKS;
            std::thread::sleep(std::time::Duration::from_secs(2));
            let last = reader.read(&card.id).unwrap();
            println!(
                "  {each:?} of processor time for a look at {} counters; load {:?}",
                last.engines.len(),
                load(Some(&first), &last)
            );
        }
    }

    /// The list of the adapters is there at once on a computer; only in a browser it is waited for.
    fn pollster_free<T>(ready: impl Future<Output = T>) -> T {
        let mut ready = std::pin::pin!(ready);
        let mut context = std::task::Context::from_waker(std::task::Waker::noop());
        match ready.as_mut().poll(&mut context) {
            std::task::Poll::Ready(ready) => ready,
            std::task::Poll::Pending => panic!("the adapters are not there at once"),
        }
    }

    #[cfg(windows)]
    fn processor_time() -> std::time::Duration {
        use windows_sys::Win32::Foundation::FILETIME;
        use windows_sys::Win32::System::Threading::{GetCurrentThread, GetThreadTimes};
        let zero = FILETIME {
            dwLowDateTime: 0,
            dwHighDateTime: 0,
        };
        let (mut made, mut ended, mut kernel, mut user) = (zero, zero, zero, zero);
        let thread = unsafe { GetCurrentThread() };
        // SAFETY: the four pointers are valid for the call, which only writes to them.
        let told = unsafe { GetThreadTimes(thread, &mut made, &mut ended, &mut kernel, &mut user) };
        assert_ne!(told, 0);
        let ticks = |t: FILETIME| u64::from(t.dwHighDateTime) << 32 | u64::from(t.dwLowDateTime);
        std::time::Duration::from_nanos((ticks(kernel) + ticks(user)) * 100)
    }

    #[cfg(unix)]
    pub(super) fn processor_time() -> std::time::Duration {
        let mut time = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        // SAFETY: the pointer is valid for the call, which only writes to it.
        let told = unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut time) };
        assert_eq!(told, 0);
        std::time::Duration::new(time.tv_sec as u64, time.tv_nsec as u32)
    }
}
