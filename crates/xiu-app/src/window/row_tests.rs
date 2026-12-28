use super::*;
use std::collections::HashMap;
use std::sync::mpsc;

/// A machine whose clock, name, load and programs the test gives. It counts what it was asked.
#[derive(Clone, Default)]
struct Made(Arc<Mutex<Parts>>);

#[derive(Default)]
struct Parts {
    clock: Clock,
    host: String,
    counters: Option<Counters>,
    averages: Option<[f64; 3]>,
    programs: HashMap<u64, String>,
    /// What the engines of each card did, and the cards that were asked for.
    cards: Vec<(CardId, graphics::Reading)>,
    cards_asked: Vec<CardId>,
    asked: Vec<u64>,
    looks: usize,
}

impl Made {
    fn new() -> Self {
        let made = Self::default();
        made.set(|p| {
            p.clock = Clock::at(1_798_140_960, 0);
            p.host = "example.test".into();
        });
        made
    }

    fn set<T>(&self, change: impl FnOnce(&mut Parts) -> T) -> T {
        change(&mut self.0.lock().unwrap())
    }

    /// `busy` of `total` more units of the processors' time have passed.
    fn passed(&self, busy: u64, total: u64) {
        self.set(|p| {
            let before = p.counters.unwrap_or(Counters {
                busy: 0,
                total: 0,
                processors: 8,
            });
            p.counters = Some(Counters {
                busy: before.busy + busy,
                total: before.total + total,
                ..before
            });
        });
    }

    /// The card worked `own` more units for Xiu and `others` for another program, of 1000 that passed.
    fn drew(&self, card: &Card, own: u64, others: u64) {
        self.set(|p| {
            let at = p.cards.iter().position(|(id, _)| *id == card.id);
            let at = at.unwrap_or_else(|| {
                p.cards.push((card.id.clone(), Default::default()));
                p.cards.len() - 1
            });
            let engines = &mut p.cards[at].1.engines;
            if engines.is_empty() {
                *engines = [true, false]
                    .map(|own| graphics::Spent {
                        who: own.into(),
                        engine: 0,
                        own,
                        busy: 0,
                        whole: 0,
                    })
                    .to_vec();
            }
            for (spent, busy) in engines.iter_mut().zip([own, others]) {
                spent.busy += busy;
                spent.whole += 1000;
            }
        });
    }
}

fn card(name: &str, luid: u64) -> Card {
    Card {
        name: name.into(),
        id: CardId::Luid(luid),
    }
}

impl Machine for Made {
    fn clock(&mut self) -> Clock {
        self.set(|p| p.clock)
    }
    fn host(&mut self) -> String {
        self.set(|p| p.host.clone())
    }
    fn counters(&mut self) -> Option<Counters> {
        self.set(|p| {
            p.looks += 1;
            p.counters
        })
    }
    fn averages(&mut self) -> Option<[f64; 3]> {
        self.set(|p| p.averages)
    }
    fn graphics(&mut self, card: &CardId) -> Option<graphics::Reading> {
        self.set(|p| {
            p.cards_asked.push(card.clone());
            let found = p.cards.iter().find(|(id, _)| id == card);
            found.map(|(_, reading)| reading.clone())
        })
    }
    fn program(&mut self, tab: &Watch) -> Option<String> {
        self.set(|p| {
            p.asked.push(tab.id);
            p.programs.get(&tab.id).cloned()
        })
    }
}

fn watch(id: u64) -> Watch {
    Watch {
        id,
        pid: 100 + id as u32,
        session: Weak::new(),
    }
}

/// More cells than the whole right side takes.
const WIDE: Option<u32> = Some(200);

fn wanted(plugins: &[&str], tabs: &[u64], room: Option<u32>) -> Wanted {
    Wanted {
        plugins: plugins.iter().map(|name| name.to_string()).collect(),
        tabs: tabs.iter().map(|&id| watch(id)).collect(),
        room,
        remote: None,
        card: None,
        seen: true,
    }
}

fn found(list: &[(u64, Option<&str>)]) -> Vec<(u64, Option<String>)> {
    let found = list.iter();
    found
        .map(|(id, name)| (*id, name.map(String::from)))
        .collect()
}

fn plugins(blocks: &[Block]) -> Vec<&str> {
    blocks.iter().map(|block| block.plugin).collect()
}

fn texts(block: &Block) -> Vec<&str> {
    fn text(item: &Item) -> Option<&str> {
        match &item.show {
            Show::Text(text) => Some(text),
            Show::Bars(_) => None,
        }
    }
    block.items.iter().filter_map(text).collect()
}

fn bars(block: &Block) -> Option<&[(u8, Ink)]> {
    block.items.iter().find_map(|item| match &item.show {
        Show::Bars(bars) => Some(bars.as_slice()),
        Show::Text(_) => None,
    })
}

/// Runs the looks as the thread does, from `from` to `to` in milliseconds: a round whenever one is due. Returns
/// the times at which the window was told to draw.
fn run(
    looker: &mut Looker,
    made: &Made,
    wanted: &Wanted,
    shown: &mut Facts,
    (from, to): (u64, u64),
    mut each: impl FnMut(u64),
) -> Vec<u64> {
    let mut draws = Vec::new();
    let mut now = from;
    while now < to {
        each(now);
        let (_, draw, next) = looker.turn(now, &mut made.clone(), wanted, shown);
        if draw {
            draws.push(now);
        }
        assert!(next >= now + SECOND, "a look within a second of the last");
        now = next;
    }
    draws
}

#[test]
fn the_share_of_busy_processors_and_the_three_averages_are_computed_from_two_readings() {
    let read = |busy, total| Counters {
        busy,
        total,
        processors: 8,
    };
    assert_eq!(share(read(100, 1000), read(350, 2000)), Some(0.25));
    assert_eq!(share(read(100, 1000), read(1100, 2000)), Some(1.));
    assert_eq!(share(read(100, 1000), read(100, 2000)), Some(0.));
    // no time passed, or a counter that ran backwards, is no measurement
    assert_eq!(share(read(100, 1000), read(100, 1000)), None);
    assert_eq!(share(read(100, 1000), read(50, 2000)), None);
    assert_eq!(share(read(100, 2000), read(200, 1000)), None);
    // The first measurement is all three numbers. After that each moves towards the number of busy processors,
    // by 1 - e^(-t/60), 1 - e^(-t/300) and 1 - e^(-t/900).
    assert_eq!(averaged(None, 2., 5000), [2.; 3]);
    let after = averaged(Some([0.; 3]), 4., 60_000);
    for (got, period) in after.iter().zip([60f64, 300., 900.]) {
        let expected = 4. * (1. - (-60. / period).exp());
        assert!((got - expected).abs() < 1e-12, "{got} {expected}");
    }
    assert!((after[0] - 2.528_482_235).abs() < 1e-8);
    assert!(after[0] > after[1] && after[1] > after[2] && after[2] > 0.);
    // nothing changes in no time, and a steady load stays what it is
    assert_eq!(averaged(Some([1., 2., 3.]), 9., 0), [1., 2., 3.]);
    assert_eq!(averaged(Some([3.; 3]), 3., 5000), [3.; 3]);
}

#[test]
fn the_load_shows_bars_the_share_and_three_numbers_in_the_colour_of_their_height() {
    // Without numbers of the system's own (Windows): the busy processors, averaged here.
    let made = Made::new();
    let mut load = Load::default();
    made.passed(0, 0);
    let block = load.look(&mut made.clone(), 0);
    assert_eq!((block.plugin, block.ground), ("load", Ground::Well));
    assert!(block.items.is_empty(), "one reading is no measurement");
    made.passed(1000, 4000);
    let block = load.look(&mut made.clone(), 5000);
    assert_eq!(texts(&block), ["CPU", "25.0%", "2.00 2.00 2.00"]);
    let drawn = bars(&block).unwrap();
    assert_eq!(drawn.len(), BARS);
    assert_eq!(drawn[BARS - 1], (25, Ink::Calm));
    assert!(drawn[..BARS - 1].iter().all(|bar| *bar == (0, Ink::Calm)));
    // what gives way first: the three numbers, then the bars, then the share with the name of what it is of
    let ranks: Vec<u8> = block.items.iter().map(|item| item.rank).collect();
    assert_eq!(ranks, [4, 3, 4, 2]);
    let measured = |block: &Block| Vec::from_iter(block.items[1..].iter().map(|item| item.ink));
    assert_eq!(block.items[0].ink, Ink::Quiet);
    assert_eq!(measured(&block), [Ink::Calm; 3]);
    // All processors busy for a minute: the bar is at its limit from 95 %, and so is the first number, which
    // cannot pass the number of processors here.
    made.passed(4000, 4000);
    let block = load.look(&mut made.clone(), 65_000);
    let numbers: Vec<f64> = texts(&block)[2]
        .split(' ')
        .map(|n| n.parse().unwrap())
        .collect();
    let first = 2. + 6. * (1. - (-1f64).exp());
    assert!((numbers[0] - first).abs() < 0.006, "{numbers:?}");
    assert!(numbers[0] > numbers[1] && numbers[1] > numbers[2] && numbers[2] > 2.);
    assert_eq!(texts(&block)[1], "100.0%");
    assert_eq!(
        bars(&block).unwrap()[BARS - 2..],
        [(25, Ink::Calm), (100, Ink::Hot)]
    );
    assert_eq!(measured(&block), [Ink::Warm; 3]);
    for (busy, ink) in [
        (69, Ink::Calm),
        (70, Ink::Warm),
        (94, Ink::Warm),
        (95, Ink::Hot),
    ] {
        let made = Made::new();
        let mut load = Load::default();
        made.passed(0, 0);
        load.look(&mut made.clone(), 0);
        made.passed(busy, 100);
        let block = load.look(&mut made.clone(), 5000);
        assert_eq!(bars(&block).unwrap()[BARS - 1], (busy as u8, ink));
        assert_eq!(block.items[2].ink, ink, "{busy}");
    }
    // The bars are the last sixteen looks, the oldest first.
    let made = Made::new();
    let mut load = Load::default();
    made.passed(0, 0);
    for look in 0..=20u64 {
        load.look(&mut made.clone(), look * 5000);
        made.passed(look + 1, 100);
    }
    let block = load.look(&mut made.clone(), 105_000);
    let heights: Vec<u8> = bars(&block).unwrap().iter().map(|bar| bar.0).collect();
    assert_eq!(heights, (6..=21).collect::<Vec<u8>>());

    // With the system's own numbers (Linux) those are shown, at once, and they may pass the processors: warm from
    // 70 % of them, hot from all of them.
    for (one, ink) in [
        (5.59, Ink::Calm),
        (5.6, Ink::Warm),
        (7.99, Ink::Warm),
        (8., Ink::Hot),
    ] {
        let made = Made::new();
        made.passed(0, 0);
        made.set(|p| p.averages = Some([one, 1.5, 0.25]));
        let mut load = Load::default();
        let block = load.look(&mut made.clone(), 0);
        assert_eq!(texts(&block), [format!("{one:.2} 1.50 0.25")]);
        assert_eq!(block.items[0].ink, ink, "{one}");
        made.passed(10, 1000);
        let block = load.look(&mut made.clone(), 5000);
        assert_eq!(
            texts(&block),
            ["CPU".into(), "1.0%".into(), format!("{one:.2} 1.50 0.25")]
        );
        // a bar has the colour of its own height, the texts that of the load
        assert_eq!(bars(&block).unwrap()[BARS - 1], (1, Ink::Calm));
        assert!(block.items[1..].iter().all(|item| item.ink == ink));
    }
    // A machine that gives no counters shows no load, and none that is made up.
    let made = Made::new();
    let block = Load::default().look(&mut made.clone(), 0);
    assert!(block.items.is_empty());
}

#[test]
fn the_systems_own_files_are_read_as_they_are_written() {
    let stat = "cpu  100 20 30 800 50 0 0 0 7 0\ncpu0 50 10 15 400 25 0 0 0 0 0\n\
                cpu1 50 10 15 400 25 0 0 0 0 0\nintr 1 2 3\ncpufreq 1\n";
    assert_eq!(
        proc_stat(stat),
        Some(Counters {
            busy: 150,
            total: 1000,
            processors: 2
        })
    );
    // an old kernel has four numbers; anything else is not this file
    let old = proc_stat("cpu 1 2 3 4\n").unwrap();
    assert_eq!((old.busy, old.total, old.processors), (6, 10, 1));
    for bad in [
        "",
        "cpu0 1 2 3 4\n",
        "cpu 1 2 3\n",
        "cpu 1 x 3 4\n",
        "cpu\n",
    ] {
        assert_eq!(proc_stat(bad), None, "{bad:?}");
    }
    assert_eq!(
        proc_loadavg("0.52 0.33 0.25 1/345 6789\n"),
        Some([0.52, 0.33, 0.25])
    );
    for bad in ["", "0.5 0.3", "a b c", "0.5 -1 0.2", "nan 1 1"] {
        assert_eq!(proc_loadavg(bad), None, "{bad:?}");
    }
}

#[test]
fn the_program_of_a_linux_tab_is_the_leader_of_its_terminals_foreground_group() {
    let stat = |pid: u32, name: &str, pgrp: u32, session: u32, foreground: i64| {
        (
            pid,
            format!("{pid} ({name}) S 1 {pgrp} {session} 34816 {foreground} 0 0"),
        )
    };
    let read = |lines: Vec<(u32, String)>| {
        move |pid: u32| {
            let found = lines.iter().find(|(id, _)| *id == pid);
            found
                .map(|(_, line)| line.clone().into_bytes())
                .ok_or_else(|| std::io::Error::from(std::io::ErrorKind::NotFound))
        }
    };
    // the shell waits: it is in the foreground itself
    let idle = vec![stat(10, "bash", 10, 10, 10)];
    assert_eq!(foreground_program(10, read(idle)).as_deref(), Some("bash"));
    // a program that the shell started has the terminal
    let vim = vec![stat(10, "bash", 10, 10, 20), stat(20, "vim", 20, 10, 20)];
    assert_eq!(foreground_program(10, read(vim)).as_deref(), Some("vim"));
    // the shell replaced itself
    let replaced = vec![stat(10, "htop", 10, 10, 10)];
    assert_eq!(
        foreground_program(10, read(replaced)).as_deref(),
        Some("htop")
    );
    // a name with blanks and brackets
    let odd = vec![
        stat(10, "sh", 10, 10, 30),
        stat(30, "my (odd) tool", 30, 10, 30),
    ];
    assert_eq!(
        foreground_program(10, read(odd)).as_deref(),
        Some("my (odd) tool")
    );
    // The leader ended, or the number is another session's process by now: not known, so the shell's name stays.
    let gone = vec![stat(10, "bash", 10, 10, 20)];
    assert_eq!(foreground_program(10, read(gone)), None);
    let other = vec![stat(10, "bash", 10, 10, 20), stat(20, "cron", 20, 99, -1)];
    assert_eq!(foreground_program(10, read(other)), None);
    // no terminal, or the shell is gone
    let none = vec![stat(10, "bash", 10, 10, -1)];
    assert_eq!(foreground_program(10, read(none)), None);
    assert_eq!(foreground_program(10, read(Vec::new())), None);
}

#[test]
fn the_day_and_the_time_are_local_and_the_host_is_named_without_its_domain() {
    // An evening in UTC, seen from two hours east, from eight hours west, and across midnight.
    let utc = 1_798_140_960;
    let clock = |offset| {
        let c = Clock::at(utc + 59, offset);
        (c.year, c.month, c.day, c.hour, c.minute)
    };
    assert_eq!(clock(0), (2026, 12, 24, 19, 36));
    assert_eq!(clock(2 * 3600), (2026, 12, 24, 21, 36));
    assert_eq!(clock(-8 * 3600), (2026, 12, 24, 11, 36));
    assert_eq!(clock(5 * 3600 + 1800), (2026, 12, 25, 1, 6));
    let made = Made::new();
    made.set(|p| p.clock = Clock::at(utc - 19 * 3600 - 31 * 60, 0));
    let date = Date.look(&mut made.clone(), 0);
    let time = Time.look(&mut made.clone(), 0);
    assert_eq!(
        (texts(&date), texts(&time)),
        (vec!["2026-12-24"], vec!["00:05"])
    );
    assert_eq!((date.ground, time.ground), (Ground::Slab, Ground::Slab));
    assert_eq!(
        (date.items[0].ink, time.items[0].ink),
        (Ink::Quiet, Ink::Bright)
    );
    assert!(!date.items[0].bold && time.items[0].bold);
    let host = Host.look(&mut made.clone(), 0);
    assert_eq!((texts(&host), host.ground), (vec!["example"], Ground::Tag));
    for (name, short) in [
        ("example", "example"),
        ("example.test\n", "example"),
        ("192.0.2.7", "192.0.2.7"),
        ("2001:db8::7", "2001:db8::7"),
        ("", ""),
    ] {
        assert_eq!(short_host(name), short);
    }
    // The ranks: the day goes before the time, and the host stays longest.
    let ranks = [&date, &time, &host].map(|block| block.items[0].rank);
    assert_eq!(ranks, [5, 6, 7]);
}

/// The plot beside the load is a graph of its own, on another ground and with its name, and is read like it: the same
/// bars, and the colours change at the same limits.
#[test]
fn the_graphics_card_has_bars_and_a_share_as_the_processors_have() {
    let made = Made::new();
    let one = Arc::new(card("One", 1));
    let mut gpu = Gpu::default();
    assert!(gpu.drawn_by(Some(&one)));
    assert_eq!(gpu.every(), Load::default().every());
    made.drew(&one, 0, 0);
    let block = gpu.look(&mut made.clone(), 0);
    assert_eq!((block.plugin, block.ground), ("gpu", Ground::Card));
    assert!(
        block.items.is_empty() && block.hint.is_empty(),
        "one reading is no measurement"
    );
    // Idle is a figure too.
    made.drew(&one, 0, 0);
    let block = gpu.look(&mut made.clone(), 5000);
    assert_eq!(texts(&block), ["GPU", "0.0%"]);
    assert_eq!(bars(&block).unwrap(), [(0, Ink::Calm); BARS]);
    assert_eq!(block.hint, "One  ·  0.0% busy  ·  0.0% by Xiu");
    // Each limit is that of the load, up to full.
    for (busy, ink) in [
        (690, Ink::Calm),
        (700, Ink::Warm),
        (940, Ink::Warm),
        (950, Ink::Hot),
        (1000, Ink::Hot),
    ] {
        made.drew(&one, 125, busy - 125);
        let block = gpu.look(&mut made.clone(), 10_000);
        assert_eq!(bars(&block).unwrap()[BARS - 1], ((busy / 10) as u8, ink));
        assert_eq!(texts(&block), ["GPU", &format!("{}.0%", busy / 10)]);
        assert_eq!(block.items[0].ink, Ink::Quiet);
        assert!(
            block.items[1..].iter().all(|item| item.ink == ink),
            "{busy}"
        );
        let hint = format!("One  ·  {}.0% busy  ·  12.5% by Xiu", busy / 10);
        assert_eq!(block.hint, hint);
    }
    // The bars are the last sixteen looks.
    for look in 0..20 {
        made.drew(&one, 0, 10 * look);
        gpu.look(&mut made.clone(), 0);
    }
    made.drew(&one, 0, 200);
    let block = gpu.look(&mut made.clone(), 0);
    let heights: Vec<u8> = bars(&block).unwrap().iter().map(|bar| bar.0).collect();
    assert_eq!(heights, (5..=20).collect::<Vec<u8>>());
}

/// With two cards in the computer the plot is of the one that draws, and what the other did is not in it. It goes to
/// the other card with Xiu, at once and without the bars of the first.
#[test]
fn the_plot_follows_the_card_that_draws_and_starts_anew_on_another() {
    let made = Made::new();
    // The same name twice: only the number that the system gives them parts them.
    let (one, two) = (card("Twin", 1), card("Twin", 2));
    let on = |card: &Card| Wanted {
        card: Some(Arc::new(card.clone())),
        ..wanted(&["load", "gpu"], &[], WIDE)
    };
    let step = || {
        made.passed(100, 1000);
        made.drew(&one, 0, 250);
        made.drew(&two, 0, 750);
    };
    step();
    let mut looker = Looker::new(&on(&one).plugins);
    let mut shown = Facts::default();
    let draws = run(
        &mut looker,
        &made,
        &on(&one),
        &mut shown,
        (0, 11_000),
        |_| step(),
    );
    assert!(draws.contains(&5000));
    let gpu = &shown.blocks[1];
    assert_eq!((gpu.plugin, texts(gpu)), ("gpu", vec!["GPU", "25.0%"]));
    assert!(
        made.set(|p| std::mem::take(&mut p.cards_asked))
            .iter()
            .all(|id| *id == one.id)
    );
    // The same card again, as after a renderer that was started anew, changes nothing and is not looked at early.
    looker.turn(11_000, &mut made.clone(), &on(&one), &mut shown);
    assert!(made.set(|p| p.cards_asked.is_empty()));
    assert_eq!(texts(&shown.blocks[1]), ["GPU", "25.0%"]);
    // Between two looks Xiu goes to the other card.
    let (_, draw, _) = looker.turn(11_100, &mut made.clone(), &on(&two), &mut shown);
    assert!(draw && shown.blocks[1].items.is_empty());
    assert_eq!(
        made.set(|p| std::mem::take(&mut p.cards_asked)),
        std::slice::from_ref(&two.id)
    );
    step();
    looker.turn(16_100, &mut made.clone(), &on(&two), &mut shown);
    let gpu = &shown.blocks[1];
    assert_eq!(texts(gpu), ["GPU", "75.0%"]);
    let heights: Vec<u8> = bars(gpu).unwrap().iter().map(|bar| bar.0).collect();
    assert_eq!(
        heights[..BARS - 1],
        [0; BARS - 1],
        "no bar of the first card"
    );
    // A plug-in that is put into the row later is told the card as well.
    looker.set(&["host".into()]);
    looker.set(&["gpu".into()]);
    let alone = Wanted {
        plugins: vec!["gpu".into()],
        ..on(&two)
    };
    step();
    looker.turn(20_000, &mut made.clone(), &alone, &mut shown);
    step();
    looker.turn(25_000, &mut made.clone(), &alone, &mut shown);
    assert_eq!(texts(&shown.blocks[0]), ["GPU", "75.0%"]);
}

/// Without a figure there is no plot and no message. The hint of the load says it, once, and only to somebody who has
/// the plot in the row.
#[test]
fn a_card_without_a_figure_has_no_plot_and_the_load_says_so() {
    let made = Made::new();
    let one = card("One", 1);
    let on = |plugins: &[&str], card: Option<&Card>| Wanted {
        card: card.map(|card| Arc::new(card.clone())),
        ..wanted(plugins, &[], WIDE)
    };
    let mut looker = Looker::new(&on(&["load", "gpu"], None).plugins);
    let mut shown = Facts::default();
    let mut look = |now, want: &Wanted| {
        made.passed(250, 1000);
        looker.set(&want.plugins);
        looker.turn(now, &mut made.clone(), want, &mut shown).0
    };
    let said = "The load of the graphics card is not known here";
    // The graphics library does not name a card.
    let none = on(&["load", "gpu"], None);
    assert_eq!(look(0, &none).blocks[0].hint, said);
    let facts = look(5000, &none);
    assert_eq!(
        facts.blocks[0].hint,
        format!("Processors  ·  25.0% busy  ·  {said}")
    );
    assert!(facts.blocks[1].items.is_empty());
    assert_eq!(texts(&facts.blocks[0])[1], "25.0%", "the load goes on");
    // It names one that the system has no counters for.
    let named = on(&["load", "gpu"], Some(&one));
    assert!(look(10_000, &named).blocks[0].hint.ends_with(said));
    // The counters come: nothing is missing, not even before the second reading.
    made.drew(&one, 0, 500);
    assert_eq!(
        look(15_000, &named).blocks[0].hint,
        "Processors  ·  25.0% busy"
    );
    made.drew(&one, 0, 500);
    assert_eq!(texts(&look(20_000, &named).blocks[1]), ["GPU", "50.0%"]);
    // They fail, and come again: the bars from before do not stand beside the new ones.
    let kept = made.set(|p| std::mem::take(&mut p.cards));
    let facts = look(25_000, &named);
    assert!(facts.blocks[1].items.is_empty() && facts.blocks[0].hint.ends_with(said));
    made.set(|p| p.cards = kept);
    assert!(look(30_000, &named).blocks[1].items.is_empty());
    made.drew(&one, 0, 100);
    let facts = look(35_000, &named);
    let heights: Vec<u8> = bars(&facts.blocks[1])
        .unwrap()
        .iter()
        .map(|b| b.0)
        .collect();
    assert_eq!((heights[BARS - 2], heights[BARS - 1]), (0, 10));
    // Who took the plot out of the row is not told of it.
    let without = on(&["load"], None);
    assert_eq!(
        look(40_000, &without).blocks[0].hint,
        "Processors  ·  25.0% busy"
    );
}

/// The tabs need the room: all of `gpu` goes before anything of `load` does.
#[test]
fn in_a_narrow_window_the_graphics_card_gives_way_before_the_load() {
    let made = Made::new();
    let one = card("One", 1);
    let all = names();
    let room = |cells| Wanted {
        card: Some(Arc::new(one.clone())),
        ..wanted(&all, &[], Some(cells))
    };
    let step = |_| {
        made.passed(250, 1000);
        made.drew(&one, 0, 250);
    };
    let mut looker = Looker::new(&room(200).plugins);
    run(
        &mut looker,
        &made,
        &room(200),
        &mut Facts::default(),
        (0, 6000),
        step,
    );
    let kept = |cells| {
        let blocks = looker.facts().shown(&room(cells)).blocks;
        [blocks[0].items.len(), blocks[1].items.len()]
    };
    // 36 cells for the load, 21 for the card and 31 for the day, the time and the host.
    assert_eq!(kept(88), [4, 3]);
    assert_eq!(kept(87), [4, 2], "the bars of the card go first");
    assert_eq!(kept(79), [4, 2]);
    assert_eq!(kept(78), [4, 0], "then its share with its name");
    assert_eq!(kept(67), [4, 0]);
    assert_eq!(kept(66), [3, 0], "and only then the load");
}

/// The system can take half a second to open the counters of a card. The time and the names of the programs are there
/// before that, and the card is looked at right after them.
#[test]
fn the_rest_of_the_row_does_not_wait_for_the_graphics_card() {
    struct Slow(Made, mpsc::Sender<()>, mpsc::Receiver<()>);
    impl Machine for Slow {
        fn clock(&mut self) -> Clock {
            self.0.clock()
        }
        fn host(&mut self) -> String {
            self.0.host()
        }
        fn counters(&mut self) -> Option<Counters> {
            self.0.counters()
        }
        fn averages(&mut self) -> Option<[f64; 3]> {
            self.0.averages()
        }
        fn graphics(&mut self, card: &CardId) -> Option<graphics::Reading> {
            let _ = self.1.send(());
            let _ = self.2.recv();
            self.0.graphics(card)
        }
        fn program(&mut self, tab: &Watch) -> Option<String> {
            self.0.program(tab)
        }
    }
    let made = Made::new();
    made.set(|p| p.programs.insert(1, "vim".into()));
    // The row waits for its thread when it goes, so `open` has to go before it when this test fails.
    let mut row = Row::default();
    let (asked, asks) = mpsc::channel();
    let (open, opens) = mpsc::channel();
    let (wake, woken) = mpsc::channel();
    row.drawn_by(Some(card("One", 1)));
    let slow = Slow(made, asked, opens);
    row.start(
        Box::new(slow),
        || 0,
        move || {
            let _ = wake.send(());
        },
    );
    row.sync(vec![watch(1)], WIDE, None, true);
    let wait = Duration::from_secs(30);
    asks.recv_timeout(wait).expect("the card is looked at");
    // It is still being opened, and the rest is on the screen.
    woken
        .try_recv()
        .expect("the window was woken for the rest before that");
    let facts = row.sync(vec![watch(1)], WIDE, None, true);
    assert_eq!(facts.programs, found(&[(1, Some("vim"))]));
    let time = facts.blocks.iter().find(|b| b.plugin == "time").unwrap();
    assert_eq!(texts(time), ["19:36"]);
    drop(open);
}

/// What the window tells: the card of the renderer that it has now.
#[test]
fn the_looks_are_told_the_card_of_the_renderer() {
    let mut row = Row::default();
    row.drawn_by(Some(card("One", 1)));
    row.sync(vec![], WIDE, None, true);
    assert_eq!(row.told().card.as_deref(), Some(&card("One", 1)));
    assert!(std::mem::take(&mut row.shared.lock().news));
    row.drawn_by(Some(card("One", 1)));
    row.sync(vec![], WIDE, None, true);
    assert!(!row.shared.lock().news, "the same card is no news");
    row.drawn_by(None);
    row.sync(vec![], WIDE, None, true);
    assert!(row.shared.lock().news && row.told().card.is_none());
}

#[test]
fn an_ssh_address_names_the_other_computer_and_three_programs_go_there() {
    for (url, names) in [
        (
            "ssh://reader@example.test:2222",
            Some(("reader@example.test", "example.test")),
        ),
        ("ssh://example.test", Some(("example.test", "example.test"))),
        (
            "ssh://reader@example.test/path",
            Some(("reader@example.test", "example.test")),
        ),
        (
            "ssh://reader@[2001:db8::7]:22",
            Some(("reader@[2001:db8::7]", "2001:db8::7")),
        ),
        (
            "ssh://[2001:db8::7]",
            Some(("[2001:db8::7]", "2001:db8::7")),
        ),
        (
            "ssh://reader@192.0.2.7",
            Some(("reader@192.0.2.7", "192.0.2.7")),
        ),
        (
            "telnet://example.test:2323",
            Some(("example.test", "example.test")),
        ),
        ("telnet://[::1]", Some(("[::1]", "::1"))),
        ("sftp://ada@box:22/a", Some(("ada@box", "box"))),
        ("sshfs://box/a", Some(("box", "box"))),
        ("ftp://ada@[::1]:21", Some(("ada@[::1]", "::1"))),
        ("file:///C:/ada@box", None),
        ("ssh://reader@", None),
        ("ssh://", None),
        ("shell://", None),
        ("wsl://ssh://example.test", None),
    ] {
        assert_eq!(remote_names(url), names, "{url}");
    }
    for far in ["ssh", "SSH.EXE", "mosh", "mosh-client", "/usr/bin/ssh"] {
        assert!(goes_elsewhere(far), "{far}");
    }
    for here in [
        "bash",
        "wsl",
        "wsl.exe",
        "sshd",
        "ssh-agent",
        "ssh-keygen",
        "scp",
        "",
    ] {
        assert!(!goes_elsewhere(here), "{here}");
    }
}

#[test]
fn the_setting_is_a_list_of_plug_ins_by_name_in_their_order() {
    assert_eq!(names(), ["load", "gpu", "date", "time", "host"]);
    assert_eq!(COLOURS.map(|c| c.0), ["classic", "vivid"]);
    let made = Made::new();
    made.passed(0, 0);
    made.set(|p| p.averages = Some([0.5, 0.33, 0.33]));
    let order = |names: &[&str]| {
        let want = wanted(names, &[], WIDE);
        let mut looker = Looker::new(&want.plugins);
        let mut shown = Facts::default();
        looker.turn(0, &mut made.clone(), &want, &mut shown);
        plugins(&shown.blocks).join(" ")
    };
    assert_eq!(
        order(&["load", "date", "time", "host"]),
        "load date time host"
    );
    assert_eq!(order(&["host", "time"]), "host time");
    // a name that no plug-in has shows nothing; the command refuses it before
    assert_eq!(order(&["time", "weather", "load"]), "time load");
    assert_eq!(order(&[]), "");
}

#[test]
fn a_plug_in_that_stays_in_a_changed_setting_keeps_what_it_knows() {
    let made = Made::new();
    made.passed(0, 0);
    let both = wanted(&["date", "load"], &[], WIDE);
    let mut looker = Looker::new(&both.plugins);
    let mut shown = Facts::default();
    looker.turn(0, &mut made.clone(), &both, &mut shown);
    made.passed(500, 1000);
    looker.turn(5000, &mut made.clone(), &both, &mut shown);
    assert_eq!(texts(&shown.blocks[1]), ["CPU", "50.0%", "4.00 4.00 4.00"]);
    // The date goes and the host comes: the load still has its readings, so its next look is a measurement.
    let fewer = wanted(&["host", "load"], &[], WIDE);
    looker.set(&fewer.plugins);
    made.passed(250, 1000);
    looker.turn(10_000, &mut made.clone(), &fewer, &mut shown);
    assert_eq!(plugins(&shown.blocks), ["host", "load"]);
    assert_eq!(texts(&shown.blocks[0]), ["example"]);
    let load = &shown.blocks[1];
    assert_eq!(texts(load)[1], "25.0%");
    assert_eq!(
        bars(load).unwrap()[BARS - 2..],
        [(50, Ink::Calm), (25, Ink::Calm)]
    );
}

#[test]
fn the_load_alone_is_drawn_as_soon_as_it_is_measured() {
    // At its first reading the load has nothing to show. What comes with the second must be drawn, though nothing
    // stood at the right before: the row's room decides it, not what the last frame happened to show.
    let made = Made::new();
    made.passed(0, 0);
    let want = wanted(&["load"], &[], WIDE);
    let mut looker = Looker::new(&want.plugins);
    let mut shown = Facts::default();
    let busy = |_| made.passed(250, 1000);
    let draws = run(&mut looker, &made, &want, &mut shown, (0, 12_000), busy);
    assert!(draws.contains(&5000), "{draws:?}");
    assert_eq!(texts(&shown.blocks[0]), ["CPU", "25.0%", "2.00 2.00 2.00"]);
    assert!(bars(&shown.blocks[0]).is_some());
}

#[test]
fn the_window_draws_only_when_something_that_the_row_shows_has_changed() {
    let all = ["load", "date", "time", "host"];
    let made = Made::new();
    made.passed(0, 0);
    let want = wanted(&all, &[], WIDE);
    let mut looker = Looker::new(&want.plugins);
    let mut shown = Facts::default();
    // A steady machine: 25 % busy, the same minute. The first look shows the day, the time and the host. The load
    // comes with its second reading, and its bars fill up, one more with each look of sixteen. After that nothing
    // on the row changes, and nothing is drawn.
    let steady = |_| made.passed(250, 1000);
    let draws = run(&mut looker, &made, &want, &mut shown, (0, 600_000), steady);
    let expected: Vec<u64> = (0..=16).map(|look| look * 5000).collect();
    assert_eq!(draws, expected);
    let looks = made.set(|p| std::mem::take(&mut p.looks));
    assert_eq!(looks, 120, "the load is looked at every five seconds");
    // The minute changes: one frame for it.
    made.set(|p| p.clock = Clock::at(1_798_140_960 + 60, 0));
    let draws = run(
        &mut looker,
        &made,
        &want,
        &mut shown,
        (600_000, 660_000),
        steady,
    );
    assert_eq!(draws, [600_000]);
    // A load that changes all the time is still drawn every five seconds at most, however often it changes.
    let mut busy = 0;
    let restless = |_| {
        busy = (busy + 37) % 900;
        made.passed(busy, 1000);
    };
    let draws = run(
        &mut looker,
        &made,
        &want,
        &mut shown,
        (660_000, 720_000),
        restless,
    );
    assert_eq!(draws.len(), 12);
    assert!(draws.windows(2).all(|pair| pair[1] - pair[0] == 5000));
    // A row with room for the day, the time and the host, but not for anything of the load: what the load does
    // draws nothing.
    let narrow = wanted(&all, &[], Some(31));
    let mut busy = 0;
    let restless = |_| {
        busy = (busy + 37) % 900;
        made.passed(busy, 1000);
    };
    let draws = run(
        &mut looker,
        &made,
        &narrow,
        &mut shown,
        (720_000, 780_000),
        restless,
    );
    assert_eq!(draws, [720_000], "what left the row is taken off once");
    assert_eq!(plugins(&shown.blocks), all);
    assert!(shown.blocks[0].items.is_empty());
    assert_eq!(texts(&shown.blocks[1]), ["2026-12-24"]);
    // One cell less, and the day has left too; the three numbers of the load are the first to go.
    let narrower = Facts::shown(&looker.facts(), &wanted(&all, &[], Some(30)));
    assert!(narrower.blocks[1].items.is_empty());
    assert_eq!(texts(&narrower.blocks[2]), ["19:37"]);
    let nearly = Facts::shown(&looker.facts(), &wanted(&all, &[], Some(52)));
    assert_eq!(texts(&nearly.blocks[0]).len(), 2);
    assert!(bars(&nearly.blocks[0]).is_some());
    // Where the tabs leave the right side no room at all, nor does the clock draw anything.
    let none = wanted(&all, &[], None);
    made.set(|p| p.clock = Clock::at(1_798_140_960 + 120, 0));
    let draws = run(
        &mut looker,
        &made,
        &none,
        &mut shown,
        (780_000, 840_000),
        |_| (),
    );
    assert_eq!(draws, [780_000]);
    assert!(shown.blocks.is_empty());
    let draws = run(
        &mut looker,
        &made,
        &none,
        &mut shown,
        (840_000, 900_000),
        |_| (),
    );
    assert!(draws.is_empty());
    // A row that is not on the screen, or has neither a plug-in nor a tab to look at, is not looked after at all.
    assert!(want.anything() && wanted(&[], &[1], None).anything());
    assert!(!wanted(&[], &[], WIDE).anything());
    let hidden = Wanted {
        seen: false,
        ..want.clone()
    };
    assert!(!hidden.anything());
}

#[test]
fn programs_are_looked_for_once_a_second_only_in_the_tabs_of_the_row() {
    let made = Made::new();
    made.set(|p| {
        p.programs.insert(1, "bash".into());
        p.programs.insert(2, "vim".into());
        p.programs.insert(3, "htop".into());
    });
    // Tab 3 is not in the row, and tab 4 has a program that cannot be told.
    let want = wanted(&[], &[1, 2, 4], None);
    let mut looker = Looker::new(&want.plugins);
    let mut shown = Facts::default();
    let draws = run(&mut looker, &made, &want, &mut shown, (0, 10_000), |_| ());
    assert_eq!(draws, [0]);
    // A tab that was looked at and gave nothing is said so: only a tab that was not looked at keeps its name.
    assert_eq!(
        shown.programs,
        found(&[(1, Some("bash")), (2, Some("vim")), (4, None)])
    );
    let asked = made.set(|p| std::mem::take(&mut p.asked));
    assert_eq!(asked.len(), 30, "ten looks at three tabs in ten seconds");
    assert!(!asked.contains(&3));
    // A program starts in a tab and ends again: one frame each time, and the name goes back to the shell's.
    made.set(|p| p.programs.insert(1, "ssh".into()));
    let draws = run(
        &mut looker,
        &made,
        &want,
        &mut shown,
        (10_000, 20_000),
        |_| (),
    );
    assert_eq!(draws, [10_000]);
    assert_eq!(shown.programs[0], (1, Some("ssh".to_string())));
    made.set(|p| p.programs.insert(1, "bash".into()));
    let draws = run(
        &mut looker,
        &made,
        &want,
        &mut shown,
        (20_000, 30_000),
        |_| (),
    );
    assert_eq!(draws, [20_000]);
    assert_eq!(shown.programs[0], (1, Some("bash".to_string())));
    // A look inside the second of the last one asks nothing.
    made.set(|p| p.asked.clear());
    looker.turn(29_500, &mut made.clone(), &want, &mut shown);
    assert!(made.set(|p| p.asked.is_empty()));
}

#[test]
fn the_host_block_names_the_other_computer_while_its_tab_is_selected() {
    let made = Made::new();
    let want = wanted(&["time", "host"], &[], WIDE);
    let mut looker = Looker::new(&want.plugins);
    let mut shown = Facts::default();
    let (facts, _, _) = looker.turn(0, &mut made.clone(), &want, &mut shown);
    let mut row = Row::default();
    assert!(row.blocks(None).is_empty());
    row.set(&want.plugins, "classic");
    row.give(facts);
    let here = row.blocks(None);
    assert_eq!(here, shown.blocks);
    assert_eq!(texts(&here[1]), ["example"]);
    assert_eq!(here[1].ground, Ground::Tag);
    let far = row.blocks(Some("build.example.test"));
    assert_eq!(texts(&far[1]), ["build"]);
    assert_eq!((far[1].ground, far[1].items[0].rank), (Ground::Remote, 7));
    // The other blocks stay. The looks lay out the same row, so the change of the name is drawn once.
    assert_eq!(far[0], here[0]);
    let there = Wanted {
        remote: Some("build.example.test".into()),
        ..want.clone()
    };
    let (_, draw, _) = looker.turn(100, &mut made.clone(), &there, &mut shown);
    assert!(draw);
    assert_eq!(shown.blocks, far);
    let (_, draw, _) = looker.turn(200, &mut made.clone(), &there, &mut shown);
    assert!(!draw);
    // The setting is followed at once, before the looks have caught up: the order, and what is not set any more.
    // Without the host's plug-in no name is put there.
    row.set(&["host".to_string(), "time".to_string()], "vivid");
    assert_eq!(row.look(), RowLook::Vivid);
    assert_eq!(plugins(&row.blocks(None)), ["host", "time"]);
    row.set(&["time".to_string()], "vivid");
    assert_eq!(plugins(&row.blocks(Some("build.example.test"))), ["time"]);
    // a set of colours that does not exist changes nothing
    row.set(&["time".to_string()], "neon");
    assert_eq!(row.look(), RowLook::Vivid);
    row.set(&[], "classic");
    assert_eq!(row.look(), RowLook::Classic);
    assert!(row.blocks(None).is_empty());
    // What the looks still hold of the old setting does not come back.
    let stale = row.sync(Vec::new(), WIDE, None, true);
    assert_eq!(plugins(&stale.blocks), ["time", "host"]);
    assert!(row.blocks(None).is_empty());
}

#[test]
fn the_window_tells_the_looks_what_the_row_shows_and_takes_what_they_found() {
    let mut row = Row::default();
    row.sync(vec![watch(1)], Some(40), Some("build.example.test"), true);
    let told = row.told();
    assert_eq!(told.room, Some(40));
    assert_eq!(told.remote.as_deref(), Some("build.example.test"));
    assert_eq!(told.plugins, ["load", "gpu", "date", "time", "host"]);
    assert!(told.tabs == [watch(1)] && told.seen);
    assert!(std::mem::take(&mut row.shared.lock().news));
    // the same again is no news for the thread
    row.sync(vec![watch(1)], Some(40), Some("build.example.test"), true);
    assert!(!row.shared.lock().news);
    // each of these is: another tab selected, another room, another setting
    row.sync(vec![watch(1)], Some(40), None, true);
    assert!(std::mem::take(&mut row.shared.lock().news));
    row.sync(vec![watch(1)], Some(39), None, true);
    assert!(std::mem::take(&mut row.shared.lock().news));
    row.set(&["host".to_string()], "classic");
    row.sync(vec![watch(1)], Some(39), None, true);
    assert!(std::mem::take(&mut row.shared.lock().news));
    assert_eq!(row.told().plugins, ["host"]);
    // What the looks found is taken as it is.
    let made = Made::new();
    let want = wanted(&["host"], &[], WIDE);
    let (facts, _, _) =
        Looker::new(&want.plugins).turn(0, &mut made.clone(), &want, &mut Facts::default());
    row.shared.lock().facts = Arc::new(facts.clone());
    assert_eq!(*row.sync(vec![watch(1)], WIDE, None, true), facts);
    assert_eq!(row.blocks(None).len(), 1);
    row.sync(vec![], None, None, false);
    let told = row.told();
    assert_eq!((told.room, told.seen, told.tabs.len()), (None, false, 0));
}

#[test]
fn the_program_of_a_windows_tab_is_the_one_that_goes_elsewhere_or_the_last_that_is_no_shell() {
    let job = |names: &[&str]| -> Vec<xiu_pty::Proc> {
        let procs = names.iter().zip(10..);
        procs
            .map(|(name, pid)| xiu_pty::Proc {
                pid,
                name: name.to_string(),
                idle_helper: false,
            })
            .collect()
    };
    for (names, program) in [
        (&["powershell.exe"][..], Some("powershell")),
        (&["powershell.exe", "vim.exe"], Some("vim")),
        // a shell in a shell: the one that listens
        (&["cmd.exe", "PowerShell.EXE"], Some("PowerShell")),
        // A program that was left running behind the shell hides neither the one that was started after it nor
        // the one that goes to another computer, wherever that stands.
        (&["powershell.exe", "notepad.exe", "vim.exe"], Some("vim")),
        (&["powershell.exe", "notepad.exe", "ssh.exe"], Some("ssh")),
        (&["powershell.exe", "ssh.exe", "notepad.exe"], Some("ssh")),
        (
            &["pwsh.exe", "mosh-client.exe", "less.exe"],
            Some("mosh-client"),
        ),
        // a shell that a program started is not taken for the program
        (&["powershell.exe", "vim.exe", "cmd.exe"], Some("vim")),
        // a name that could not be read is no program
        (&["", "powershell.exe"], Some("powershell")),
        (&["powershell.exe", ""], Some("powershell")),
        (&[""], None),
        (&[], None),
    ] {
        // The first is the shell, and it started the others.
        let shell = |pid| (pid > 10).then_some(10);
        assert_eq!(job_program(&job(names), shell), program, "{names:?}");
    }
    // What a program starts for itself, and Windows' console host, do not take its place, also through a shell.
    let names = [
        "zeta.exe",
        "monitor.exe",
        "conhost.exe",
        "sh.exe",
        "git.exe",
        "conhost.exe",
    ];
    let parent = |pid| [None, Some(10), Some(11), Some(11), Some(13), Some(14)][pid as usize - 10];
    for shown in 2..=names.len() {
        assert_eq!(
            job_program(&job(&names[..shown]), parent),
            Some("monitor"),
            "{shown}"
        );
    }
    // A helper that zeta keeps ready is newer than the shell started in it, and is not what listens.
    let mut helped = job(&["zeta.exe", "cmd.exe", "zeta.exe"]);
    helped[2].idle_helper = true;
    assert_eq!(job_program(&helped, |_| Some(10)), Some("cmd"));
    // Two that say they started each other end the search.
    let circle = |pid| Some(if pid == 10 { 11 } else { 10 });
    assert_eq!(
        job_program(&job(&["pwsh.exe", "vim.exe"]), circle),
        Some("vim")
    );
}

/// The thread itself, with a machine that is made up and a clock that stands still: it looks when the row is seen,
/// leaves what it found, wakes the window once for it, and ends when the row goes.
#[test]
fn the_thread_looks_only_while_the_row_is_seen_and_wakes_the_window_for_news() {
    let made = Made::new();
    made.set(|p| p.programs.insert(1, "vim".into()));
    let (wake, woken) = mpsc::channel();
    let mut row = Row::default();
    row.start(Box::new(made.clone()), || 0, move || wake.send(()).unwrap());
    let wait = Duration::from_secs(30);
    // not seen: no look, however long
    row.sync(vec![watch(1)], WIDE, None, false);
    assert!(woken.recv_timeout(Duration::from_millis(300)).is_err());
    assert!(made.set(|p| p.asked.is_empty() && p.looks == 0));
    row.sync(vec![watch(1)], WIDE, None, true);
    woken
        .recv_timeout(wait)
        .expect("the window is woken for the first look");
    let facts = row.sync(vec![watch(1)], WIDE, None, true);
    assert_eq!(facts.programs, found(&[(1, Some("vim"))]));
    assert_eq!(plugins(&facts.blocks), names());
    // The clock stands still, so nothing changes: no second wake.
    assert!(woken.recv_timeout(Duration::from_millis(300)).is_err());
    // News that change nothing on the row wake nobody either: a cell less of room, in which all still fits.
    row.sync(vec![watch(1)], Some(199), None, true);
    assert!(woken.recv_timeout(Duration::from_millis(300)).is_err());
    assert!(!row.shared.lock().news, "the thread took the news");
    // A change of the setting is followed at once, and the looks follow it: the window is woken for a row that
    // shows less.
    row.set(&["host".to_string()], "classic");
    assert_eq!(row.blocks(None).len(), 1);
    row.sync(vec![], WIDE, None, true);
    woken
        .recv_timeout(wait)
        .expect("the window is woken for the changed row");
    // With the row the thread ends, and lets go of the window.
    drop(row);
    let _ = woken.try_iter().count();
    assert_eq!(woken.try_recv(), Err(mpsc::TryRecvError::Disconnected));
}
