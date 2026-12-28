//! The counter with a made-up clock: no window, no renderer and no waiting.
use super::*;
use crate::tab::tests::Harness;
use crate::window::tests::ui;
use xiu_core::menu;
use xiu_pty::lifecycle::Kind;

fn ms(ms: u64) -> Duration {
    Duration::from_millis(ms)
}

/// A frame that something changed for: it took `took` tenths of a millisecond and was handed over at `at`.
fn frame(frames: &mut Frames, at: Duration, took: u64) {
    let took = Duration::from_micros(took * 100);
    frames.begin(at.saturating_sub(took));
    frames.end(at, took);
}

/// What the event loop does for the figure between two times, woken each millisecond. The times of its own frames.
fn wait(frames: &mut Frames, from: u64, to: u64) -> Vec<(u64, String)> {
    let mut own = Vec::new();
    for now in from..to {
        if frames.begin_own(ms(now)) {
            frames.begin(ms(now));
            frames.end(ms(now), ms(1));
            own.push((now, frames.text().trim().into()));
        }
    }
    own
}

/// `count` frames a second from `from` to `to`, in milliseconds.
fn steady(frames: &mut Frames, count: u64, from: u64, to: u64) {
    for n in from * count / 1000..to * count / 1000 {
        frame(frames, Duration::from_micros(n * 1_000_000 / count), 41);
    }
}

/// The figure is there to be believed: 60 frames in each second are 60, in every text that is shown.
#[test]
fn a_steady_sixty_reads_sixty() {
    let mut frames = Frames::new(ms(0));
    steady(&mut frames, 60, 0, 1100);
    for second in 0..5 {
        let from = 1100 + second * 1000;
        for part in 0..10 {
            steady(&mut frames, 60, from + part * 100, from + part * 100 + 100);
            if second > 0 {
                assert_eq!(frames.text(), " 60 fps  4.1 ms");
            }
        }
    }
    // No more is kept than one second of them, however long it runs.
    assert!(frames.shown.len() <= 60, "{}", frames.shown.len());
}

/// In the first second a count would be of a part of it only, and a wrong one. It is not told.
#[test]
fn no_count_is_told_before_a_whole_second() {
    let mut frames = Frames::new(ms(5000));
    frame(&mut frames, ms(5010), 41);
    assert_eq!(frames.text(), " -- fps   -- ms");
    steady(&mut frames, 60, 5020, 5900);
    assert_eq!(frames.text(), " -- fps  4.1 ms");
    steady(&mut frames, 60, 5900, 6700);
    assert_eq!(frames.text(), " 60 fps  4.1 ms");
}

/// One slow frame is a stutter: fewer frames are shown in that second, and the median does not follow the one, as a
/// mean would.
#[test]
fn a_stutter_lowers_the_count_and_not_the_median() {
    let mut frames = Frames::new(ms(0));
    steady(&mut frames, 60, 0, 2000);
    frame(&mut frames, ms(2300), 3000);
    steady(&mut frames, 60, 2310, 2900);
    let told = frames.told(ms(2900));
    assert_eq!(told, format!("{:>3} fps  4.1 ms", frames.shown.len()));
    assert!((40..45).contains(&frames.shown.len()), "{told}");
    // A second later it is over.
    steady(&mut frames, 60, 2900, 3900);
    assert_eq!(frames.told(ms(3899)), " 60 fps  4.1 ms");
}

/// The one in the middle, whatever order they came in, and between the two in the middle of an even number.
#[test]
fn the_median_is_of_the_times_in_their_order() {
    let mut frames = Frames::new(ms(0));
    for (n, took) in [80, 20, 1000].into_iter().enumerate() {
        frame(&mut frames, ms(1000 + n as u64), took);
    }
    assert_eq!(frames.told(ms(1100)), "  3 fps  8.0 ms");
    let mut frames = Frames::new(ms(0));
    for (n, took) in [80, 20, 1000, 40].into_iter().enumerate() {
        frame(&mut frames, ms(1000 + n as u64), took);
    }
    assert_eq!(frames.told(ms(1100)), "  4 fps  6.0 ms");
}

/// The window rests when nothing changes. The figure may not keep it awake: it comes down in two frames of its own,
/// says `idle` when a second has passed without one, and asks for nothing more.
#[test]
fn a_window_that_rests_says_idle_and_draws_no_more() {
    let mut frames = Frames::new(ms(0));
    steady(&mut frames, 60, 0, 3000);
    let last = frames.last.as_millis() as u64;
    let own = wait(&mut frames, last + 1, last + 60_000);
    let texts: Vec<_> = own.iter().map(|(_, text)| text.as_str()).collect();
    assert_eq!(texts, ["30 fps  4.1 ms", "idle"], "{own:?}");
    assert!(
        own.windows(2).all(|two| two[1].0 - two[0].0 >= 500),
        "{own:?}"
    );
    assert!((1000..1010).contains(&(own[1].0 - last)), "{own:?}");
    assert_eq!(frames.due(), None, "it would wake for nothing");
}

/// Its own frames are no measure of anything: counted, the figure would show itself, and never come to rest.
#[test]
fn its_own_frames_are_not_counted_and_one_beside_them_is() {
    let mut frames = Frames::new(ms(0));
    frame(&mut frames, ms(3000), 41);
    let own = wait(&mut frames, 3001, 3600);
    assert_eq!(own, [(3500, "idle  4.1 ms".into())]);
    assert_eq!(frames.shown.len(), 1);
    // Something changes right after it.
    frame(&mut frames, ms(3601), 41);
    assert_eq!(frames.shown.len(), 2);
}

/// A frame that was missed and is asked for again at once is still the figure's. Any other that comes later is not, and
/// is counted: the window was uncovered, or somebody pressed a key.
#[test]
fn only_a_frame_that_is_asked_for_again_stays_its_own() {
    let missed = |retry, in_a_row| {
        let mut frames = Frames::new(ms(0));
        frame(&mut frames, ms(3000), 41);
        assert!(frames.begin_own(ms(3500)));
        if let Some(retry) = retry {
            frames.missed(retry, in_a_row);
        }
        frames.end_own();
        frame(&mut frames, ms(3600), 41);
        frames.shown.len()
    };
    assert_eq!(missed(Some(Retry::Now), 1), 1);
    assert_eq!(missed(Some(Retry::Lost), MAX_MISSES_IN_A_ROW), 1);
    assert_eq!(missed(Some(Retry::WhenVisible), 1), 2);
    // No more is asked for after so many.
    assert_eq!(missed(Some(Retry::Now), MAX_MISSES_IN_A_ROW + 1), 2);
    // The draw ended before there was a frame: the window was just hidden.
    assert_eq!(missed(None, 0), 2);
}

/// A cursor that blinks draws a frame each 530 ms. One or two of them are in any second, and the figure adds none to
/// say so again and again. Read as a speed, "1 fps" would be a fault, and nothing is wrong.
#[test]
fn a_blinking_cursor_is_idle_and_keeps_the_time_of_a_frame() {
    let mut frames = Frames::new(ms(0));
    for n in 0..20 {
        let at = n * 530;
        frame(&mut frames, ms(at), 41);
        let own = wait(&mut frames, at + 1, at + 530);
        if n > 3 {
            assert_eq!(frames.text(), "   idle  4.1 ms");
            assert!(own.is_empty(), "{own:?}");
        }
    }
}

/// Numbers that change with each frame cannot be read, and a look that found nothing new is not repeated at once: the
/// loop would turn without a rest.
#[test]
fn the_text_stands_for_half_a_second_and_so_does_a_look_that_found_nothing_new() {
    let mut frames = Frames::new(ms(0));
    let mut texts = Vec::new();
    for n in 0..200 {
        frame(&mut frames, ms(n * 10), 20 + n);
        if texts.last().is_none_or(|text| text != frames.text()) {
            texts.push(frames.text().to_string());
        }
    }
    assert!((3..=5).contains(&texts.len()), "{texts:?}");
    let mut frames = Frames::new(ms(0));
    frame(&mut frames, ms(3000), 41);
    frames.text = frames.told(ms(3500));
    assert!(!frames.begin_own(ms(3500)));
    assert_eq!(frames.due(), Some(ms(4000)));
}

/// A second that has other frames needs none of the figure's.
#[test]
fn it_draws_none_of_its_own_while_others_are_drawn() {
    let mut frames = Frames::new(ms(0));
    for n in 0..30 {
        frame(&mut frames, ms(n * 400), 41);
        assert_eq!(wait(&mut frames, n * 400 + 1, n * 400 + 400), []);
    }
    assert!(frames.text().ends_with("  4.1 ms"), "{}", frames.text());
}

/// Text that changes its length would jump about while one reads it.
#[test]
fn every_text_has_the_same_width() {
    let mut frames = Frames::new(ms(0));
    let mut texts = vec![idle(), frames.told(ms(10))];
    for (count, took) in [
        (1, 0),
        (9, 5),
        (60, 99),
        (144, 166),
        (240, 999),
        (2000, 1000),
    ] {
        frames.shown = (0..count)
            .map(|_| (ms(5000), Duration::from_micros(took * 100)))
            .collect();
        texts.push(frames.told(ms(5001)));
    }
    frames.shown = [
        (ms(5000), Duration::from_micros(99_960)),
        (ms(5000), ms(90_000)),
    ]
    .into();
    texts.push(frames.told(ms(5001)));
    for text in &texts {
        assert_eq!(text.len(), CELLS, "{texts:?}");
    }
    assert_eq!(texts[5], "144 fps 16.6 ms");
}

/// Off is how Xiu comes, and costs nothing: there is no counter, and the clock is not read for a frame.
#[test]
fn off_there_is_no_counter_and_no_clock_is_read() {
    let started = Instant::now();
    let mut surfaces = Surfaces::default();
    surfaces.switch_frames(false, || panic!("the clock was read"));
    assert!(surfaces.frames.is_none());
    let begins = surfaces.frame_begins(|| panic!("the clock was read"), started);
    assert_eq!(begins, None);
    surfaces.switch_frames(true, || ms(7));
    assert_eq!(
        surfaces.frame_begins(|| started + ms(9), started),
        Some(started + ms(9))
    );
    // What stays on goes on counting, and off forgets all of it.
    surfaces.switch_frames(true, || panic!("begun again"));
    assert!(surfaces.frames.is_some());
    surfaces.switch_frames(false, || panic!("the clock was read"));
    assert!(surfaces.frames.is_none());
}

/// The row in the menu, the command and the store are one switch. The menu shows how it stands, the one of a right
/// click too, and the choice is there again at the next start.
#[test]
fn the_menu_switches_the_figure_and_the_choice_is_kept() {
    fn mark(items: &[menu::MenuItem]) -> Option<Option<bool>> {
        items.iter().find_map(|item| match item.action {
            menu::Action::ToggleFrames => Some(item.spoken.checked),
            _ => mark(&item.children),
        })
    }
    let mut x = ui(Harness::new(Kind::Linux).tab);
    x.sync_console();
    assert_eq!(x.store.load_frames().unwrap(), None);
    for on in [true, false] {
        for context in [false, true] {
            if context {
                x.terminal_menu(0, (40., 60.), None);
            } else {
                x.open_menu();
            }
            let menu = x.surfaces.menu.take().unwrap();
            assert_eq!(mark(&menu.items), Some(Some(!on)), "{context}");
        }
        x.toggle_frames();
        assert_eq!(x.surfaces.frames.is_some(), on);
        assert_eq!(x.store.load_frames().unwrap(), Some(on));
    }
    xiu_command::Context::set_frames(x.shell.as_mut().unwrap(), true);
    x.sync_console();
    assert!(x.surfaces.frames.is_some());
    assert_eq!(x.store.load_frames().unwrap(), Some(true));
    x.shell.as_mut().unwrap().set_frames(false);
    x.keep_frames();
    assert!(x.surfaces.frames.is_none());
    x.restore_frames();
    assert!(x.surfaces.frames.is_some(), "the choice of the last time");
}

/// Nothing chosen: shown in a test build, not in a release. A choice counts more than the version, both ways.
#[test]
fn a_test_build_shows_the_figure_until_a_person_chooses() {
    let mut x = ui(Harness::new(Kind::Linux).tab);
    x.sync_console();
    for (version, is) in [
        ("1.0.15.8a", true),
        ("1.0.15.8b", true),
        ("1.0.16.1", false),
    ] {
        x.restore_frames_of(version);
        assert_eq!(x.surfaces.frames.is_some(), is, "{version}");
        assert_eq!(x.store.load_frames().unwrap(), None, "no choice was made");
    }
    for kept in [true, false] {
        x.store.save_frames(kept).unwrap();
        for version in ["1.0.15.8a", "1.0.16.1"] {
            x.restore_frames_of(version);
            assert_eq!(x.surfaces.frames.is_some(), kept, "{version}");
        }
    }
}

/// No window in tests: the places where the window's own loop takes the figure in, each kept as it is written.
#[test]
fn the_window_s_loop_times_each_frame_and_draws_for_the_figure_last() {
    let window: String = include_str!("../window.rs").split_whitespace().collect();
    for part in [
        // From the very start of a frame. Later it would leave out a part of the work.
        "letbegins=self.frame_begins();let(Some(window),Some(renderer))=",
        "renderer.time_frame(begins);",
        "self.frame_ends(outcome);",
        // After all others had their say, or its frame would take the place of one that is counted.
        "letdeadline=self.frames_wait(event_loop,redraw||blink_redraw,deadline);event_loop.set_control_flow(",
        "Some(menu::Action::ToggleFrames)=>self.toggle_frames(),",
        "self.start_text();self.restore_frames();",
    ] {
        assert!(window.contains(part), "{part}");
    }
    let own: String = include_str!("frames.rs").split_whitespace().collect();
    // A renderer that failed in that frame is started again by the next turn of the loop, which has to come.
    let turn = own
        .split_once("self.draw_or_recover(event_loop);")
        .unwrap()
        .1;
    let turn = turn
        .split_once("returnSome(now.as_millis()asu64);")
        .unwrap()
        .0;
    assert!(turn.contains("frames.end_own();") && !turn.contains("letdue="));
    let chrome: String = include_str!("../tab/widget_input.rs")
        .split_whitespace()
        .collect();
    assert!(chrome.contains("frames:self.frames.as_ref().map(|frames|frames.text()),"));
}

/// Chosen in the window's menu or in the one of a right click, it is the window's own action.
#[test]
fn the_row_of_the_menu_reaches_the_window() {
    let mut x = ui(Harness::new(Kind::Linux).tab);
    for context in [false, true] {
        if context {
            x.terminal_menu(0, (40., 60.), None);
        } else {
            x.open_menu();
        }
        let open = x.surfaces.menu.as_mut().unwrap();
        if context {
            let last = open.items.len() - 1;
            assert_eq!(menu::activate(open, last), menu::MenuOutcome::Stay);
        }
        let view = open.items.iter().position(|i| i.id == "xiu.view").unwrap();
        assert_eq!(menu::activate(open, view), menu::MenuOutcome::Stay);
        let row = open.items.iter().position(|i| i.id == "xiu.view.frames");
        let outcome = menu::activate(open, row.unwrap());
        assert_eq!(x.window_choice(outcome), Some(menu::Action::ToggleFrames));
        assert!(x.surfaces.menu.is_none(), "the menu goes with the choice");
    }
}
