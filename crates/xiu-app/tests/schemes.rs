#[path = "../src/schemes.rs"]
mod schemes;

use std::{cell::RefCell, io};
use xiu_core::WindowPlace;
use xiu_core::shell::{Key, Shell, ShellInfo};
use xiu_core::state::{MemoryStore, PlaceStore};

struct Messages;

thread_local! {
    static LOG: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

impl log::Log for Messages {
    fn enabled(&self, _: &log::Metadata<'_>) -> bool {
        true
    }

    fn log(&self, record: &log::Record<'_>) {
        LOG.with_borrow_mut(|log| log.push(record.args().to_string()));
    }

    fn flush(&self) {}
}

fn take_log() -> Vec<String> {
    static LOGGER: Messages = Messages;
    static INSTALL: std::sync::Once = std::sync::Once::new();
    INSTALL.call_once(|| {
        log::set_logger(&LOGGER).unwrap();
        log::set_max_level(log::LevelFilter::Warn);
    });
    LOG.take()
}

fn shell() -> Shell {
    Shell::new(ShellInfo {
        version: "test".into(),
        renderer: "noop".into(),
        adapter: String::new(),
        account: String::new(),
    })
}

fn choose(shell: &mut Shell, name: &str) {
    shell.key(Key::Text(format!("scheme set {name}")));
    shell.key(Key::Enter);
}

#[test]
fn saved_choices_are_opt_in_and_invalid_names_survive_until_an_explicit_choice() {
    let _ = take_log();
    let registry = schemes::registry();
    let store = MemoryStore::new();
    let mut shell = shell();
    assert_eq!(schemes::start(&mut shell, &registry, &store), None);
    assert_eq!(shell.scheme(), None);
    assert!(!shell.overlay(), "the scheme does not show the text");
    shell.set_overlay(true);
    assert_eq!(store.load_scheme().unwrap(), None);
    assert!(take_log().is_empty());

    for name in ["ball", "mystify"] {
        store.save_scheme(name).unwrap();
        assert_eq!(schemes::start(&mut shell, &registry, &store), None);
        assert_eq!(shell.scheme(), Some(name));
        assert!(take_log().is_empty());
    }
    for name in ["missing", &"a".repeat(33), "not a name", "BALL", ""] {
        store.save_scheme(name).unwrap();
        assert_eq!(schemes::start(&mut shell, &registry, &store), None);
        assert_eq!(shell.scheme(), None);
        assert_eq!(store.load_scheme().unwrap().as_deref(), Some(name));
        assert_eq!(take_log().len(), 1);
    }
    choose(&mut shell, "none");
    assert_eq!(schemes::save(&mut shell, &store, &mut false), None);
    assert_eq!(store.load_scheme().unwrap().as_deref(), Some("none"));
    assert_eq!(schemes::start(&mut shell, &registry, &store), None);
    assert_eq!(shell.scheme(), None);
    assert!(take_log().is_empty());
}

struct UnavailableStore;

impl PlaceStore for UnavailableStore {
    fn load(&self) -> io::Result<Option<WindowPlace>> {
        unreachable!()
    }

    fn save(&self, _: &WindowPlace) -> io::Result<()> {
        unreachable!()
    }

    fn load_scheme(&self) -> io::Result<Option<String>> {
        Err(io::ErrorKind::PermissionDenied.into())
    }

    fn save_scheme(&self, _: &str) -> io::Result<()> {
        Err(io::ErrorKind::PermissionDenied.into())
    }
}

#[test]
fn unreadable_store_and_repeated_write_failures_are_reported_once_each() {
    let _ = take_log();
    let mut shell = shell();
    let store = UnavailableStore;
    assert_eq!(
        schemes::start(&mut shell, &schemes::registry(), &store),
        Some("Could not read background scheme")
    );
    assert_eq!(shell.scheme(), None);
    assert_eq!(take_log().len(), 1);
    shell.set_overlay(true);
    let mut warned = false;
    for (name, notice) in [
        ("ball", Some("Could not save background scheme")),
        ("mystify", None),
    ] {
        choose(&mut shell, name);
        assert_eq!(schemes::save(&mut shell, &store, &mut warned), notice);
        assert_eq!(shell.scheme(), Some(name));
    }
    assert_eq!(take_log().len(), 1);
}

#[test]
fn blocked_animation_has_no_time_for_the_painter_or_next_frame() {
    let time = |visible, covered, animate, reduced| {
        schemes::animation_time(42.0, visible, covered, animate, reduced)
    };
    assert_eq!(time(true, false, true, false), Some(42.0));
    assert_eq!(time(false, false, true, false), None);
    assert_eq!(time(true, true, true, false), None);
    assert_eq!(time(true, false, false, false), None);
    assert_eq!(time(true, false, true, true), None);
}

#[test]
fn windows_and_tabs_only_allow_scheme_work_while_it_can_be_seen() {
    let size = (640, 480);
    assert!(schemes::window_exposed(size, Some(true), false, false));
    assert!(schemes::window_exposed(size, None, false, false));
    assert!(!schemes::window_exposed(size, Some(false), false, false));
    assert!(!schemes::window_exposed(size, Some(true), true, false));
    assert!(!schemes::window_exposed(size, Some(true), false, true));
    assert!(!schemes::window_exposed((0, 480), Some(true), false, false));

    let mut term = xiu_term::Term::new(Default::default());
    assert!(!schemes::tab_covers_scheme(&term));
    term.advance(b"\x1b[?5h");
    assert!(schemes::tab_covers_scheme(&term));
    term.advance(b"\x1b[?5l");
    assert!(!schemes::tab_covers_scheme(&term));
    term.advance(b"\x1b]11;#123456\x07");
    assert!(schemes::tab_covers_scheme(&term));
    term.advance(b"\x1b]111\x07");
    assert!(!schemes::tab_covers_scheme(&term));
}

#[test]
fn demos_are_available_but_none_is_selected() {
    let r = schemes::registry();
    assert_eq!(r.default_name(), None);
    let names: Vec<&str> = r.names().iter().map(|(name, _)| *name).collect();
    assert_eq!(names, ["ball", "mystify"]);
    assert!(r.entries().iter().all(|e| xiu_scheme::valid_name(e.name)));
    // what each entry makes is the scheme it names
    for e in r.entries() {
        let made = (e.make)(xiu_scheme::SEED);
        assert_eq!(made.name(), e.name);
        assert_eq!(made.description(), e.description);
    }
}

#[test]
fn each_frame_uses_its_own_text_and_refresh_and_restores_the_globals() {
    let frame = schemes::compiled().scope.unwrap();
    let original = (xiu_demos::text_shown(), xiu_demos::refresh());
    for (text, refresh) in [
        (true, Some(1.0 / 120.0)),
        (false, None),
        (true, Some(1.0 / 60.0)),
    ] {
        frame(text, refresh, &mut || {
            assert_eq!(xiu_demos::text_shown(), text);
            assert_eq!(xiu_demos::refresh(), refresh);
        });
    }
    // Values that differ from the ones before, so that a frame which leaves them shows.
    let other = (!original.0, original.1.map_or(Some(0.5), |_| None));
    frame(other.0, other.1, &mut || {});
    assert_eq!((xiu_demos::text_shown(), xiu_demos::refresh()), original);
    let failed = std::panic::catch_unwind(|| frame(other.0, other.1, &mut || panic!("demo")));
    assert!(failed.is_err());
    assert_eq!((xiu_demos::text_shown(), xiu_demos::refresh()), original);
    frame(original.0, original.1, &mut || {
        assert_eq!((xiu_demos::text_shown(), xiu_demos::refresh()), original);
    });
}

#[test]
fn a_monitors_rate_is_a_refresh_length() {
    assert_eq!(schemes::refresh_seconds(Some(60_000)), Some(1.0 / 60.0));
    assert_eq!(schemes::refresh_seconds(Some(144_000)), Some(1.0 / 144.0));
    let fractional = schemes::refresh_seconds(Some(59_940)).unwrap();
    assert!((fractional - 1.0 / 59.94).abs() < 1e-12);
    assert_eq!(schemes::refresh_seconds(Some(0)), None);
    assert_eq!(schemes::refresh_seconds(None), None);
}

#[test]
fn a_monitor_that_names_no_rate_at_the_open_is_asked_again_by_the_frames() {
    // Wayland: no output entered at the open, so none; a later frame hears the rate
    let mut ask = schemes::RefreshAsk::default();
    assert!(ask.heard(None), "the first answer is always said");
    assert!(!ask.heard(None), "the same answer is not said twice");
    let mut asked = 0;
    while ask.after_frame() {
        asked += 1;
    }
    assert_eq!(
        asked,
        schemes::RefreshAsk::FRAMES,
        "the frames ask a limited number of times"
    );
    assert!(!ask.after_frame());
    // a reveal, move, resize, scale or the window seen again starts them over
    ask.rearm();
    assert!(ask.after_frame());
    assert!(ask.heard(Some(60_000)), "the rate, once heard, is said");
    assert_eq!(ask.seconds(), Some(1.0 / 60.0));
    assert!(!ask.after_frame(), "a known rate is not asked per frame");
    ask.rearm();
    assert!(
        !ask.after_frame(),
        "nor after an event; the event itself asks"
    );
    assert!(!ask.heard(Some(60_000)));
    assert!(ask.heard(Some(144_000)), "another monitor's rate is said");
    assert_eq!(ask.seconds(), Some(1.0 / 144.0));
}
