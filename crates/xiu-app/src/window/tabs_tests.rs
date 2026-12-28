use super::*;
use crate::tab::tests::{Harness, OnceStarter, Turns, stand_in};
use crate::window::address::Bar;
use crate::window::tests::{empty_ui, recv, stroke, ui};
use winit::event::{ElementState::*, MouseButton};
use xiu_command::TabRequest::{Rename, Select};
use xiu_core::shell::Key;
use xiu_pty::lifecycle::Kind;
use xiu_term::ViewerAction;

#[test]
fn visual_motion_off_cancels_a_bell_flash_and_its_expiry_frame() {
    let mut x = ui(Harness::new(Kind::Linux).tab);
    x.shell.as_mut().unwrap().set_animation(false);
    let tab = x.surfaces.tabs.as_mut().unwrap();
    tab.ring_bell(0, true);
    assert!(tab.flashing(0));
    tab.take_chrome_dirty();
    assert!(x.poll_tabs(1, &mut false, &mut None).is_none());
    assert!(!x.surfaces.tabs.as_mut().unwrap().flashing(1));
    let mut redraw = false;
    assert!(x.poll_tabs(100, &mut redraw, &mut None).is_none());
    assert!(!redraw);
}

#[test]
fn a_bell_asks_for_attention_behind_other_windows_even_without_motion() {
    for (focused, rang) in [(true, false), (false, true)] {
        let mut x = ui(Harness::new(Kind::Linux).tab);
        x.shell.as_mut().unwrap().set_animation(false);
        x.focused = focused;
        let tab = x.surfaces.tabs.as_mut().unwrap();
        tab.state.with(|s| s.term.advance(b"\x07"));
        assert!(x.tab_wake(1).is_none());
        // Within the rate limit of a bell that rang, another gets no attention.
        let tab = x.surfaces.tabs.as_mut().unwrap();
        assert!(!tab.flashing(0));
        assert_eq!(!tab.ring_bell(0, false), rang, "focused: {focused}");
    }
}

#[test]
fn inactive_history_eviction_updates_charges_search_selection_and_viewport() {
    use xiu_term::scrollback::SbRow;
    use xiu_term::select::{Point, SelKind};

    let mut x = with_profiles(&["new tools"]);
    let row = std::mem::size_of::<SbRow>() + 4;
    x.surfaces.tabs = Tabs::with_history_limit(2 * row);
    let budget = x.surfaces.tabs.history.clone();
    let (a, _a) = stand_in(Kind::Conpty, std::io::sink());
    let (b, _b) = stand_in(Kind::Linux, std::io::sink());
    x.open_profile("tools", true, &desktop(&a));
    let quiet = x.surfaces.tabs.as_ref().unwrap().state.clone();
    quiet.with(|s| {
        let t = &mut s.term;
        t.advance(b"gone\r\nkept\x1b[2S");
        assert_eq!(t.find_all("gone").len(), 1);
        t.select_start(Point { line: 0, col: 0 }, SelKind::Chars);
        t.select_extend(Point { line: 0, col: 3 });
        assert_eq!(t.selection_text().as_deref(), Some("gone"));
        s.scroll.anchor = Some(0);
    });
    assert_eq!(budget.total(), 2 * row);
    x.open_address("shell://", false, true, &desktop(&b));
    let active = x.surfaces.tabs.as_ref().unwrap();
    assert!(!Arc::ptr_eq(&active.state, &quiet));
    active.state.with(|s| s.term.advance(b"more\x1b[S"));
    assert_eq!(budget.total(), 3 * row);

    x.poll_tabs(0, &mut false, &mut None);
    assert_eq!(budget.total(), 2 * row);
    quiet.with(|s| {
        let t = &s.term;
        assert_eq!(t.scrollback().bytes(), row);
        assert_eq!(t.scrollback().budget_evicted, 1);
        assert_eq!(s.scroll.anchor, Some(1));
        assert!(t.selection().is_none());
        assert_eq!(t.selection_text(), None);
        assert!(t.find_all("gone").is_empty());
        assert_eq!(t.find_all("kept")[0].start.line, 1);
    });
    x.surfaces.tabs.as_ref().unwrap().state.with(|s| {
        assert_eq!(s.term.scrollback().bytes(), row);
        assert_eq!(s.term.find_all("more").len(), 1);
    });
}

#[test]
fn active_history_survives_older_inactive_lines_even_after_switch_and_close() {
    use xiu_term::scrollback::SbRow;
    use xiu_term::select::{Point, SelKind};
    let mut x = with_profiles(&["new tools"]);
    let row = std::mem::size_of::<SbRow>() + 4;
    x.surfaces.tabs = Tabs::with_history_limit(5 * row);
    let budget = x.surfaces.tabs.history.clone();
    let (a, _a) = stand_in(Kind::Linux, std::io::sink());
    let (b, _b) = stand_in(Kind::Linux, std::io::sink());
    let (c, _c) = stand_in(Kind::Linux, std::io::sink());
    x.open_profile("tools", true, &desktop(&a));
    let active = x.surfaces.tabs.as_ref().unwrap().state.clone();
    active.with(|s| s.term.advance_at(1, b"live\r\nlive\r\nlive\x1b[3S"));
    x.open_address("shell://", false, true, &desktop(&b));
    let later = x.surfaces.tabs.as_ref().unwrap().state.clone();
    x.open_profile("tools", true, &desktop(&c));
    let quiet = x.surfaces.tabs.as_ref().unwrap().state.clone();
    let point = Point { line: 0, col: 0 };
    quiet.with(|s| {
        let t = &mut s.term;
        t.advance_at(2, b"\x1b]8;;https://example.org\x07gone\x1b]8;;\x07\x1b[S");
        assert_eq!(t.link_at_point(point), Some("https://example.org"));
        t.select_start(point, SelKind::Chars);
        t.select_extend(Point { line: 0, col: 3 });
    });
    x.open_find();
    assert!(x.find_ime(&Ime::Commit("gone".into())));
    assert!(x.surfaces.find.as_ref().unwrap().current_match().is_some());
    x.select_id(1);
    later.with(|s| s.term.advance_at(3, b"next\x1b[S"));
    x.poll_tabs(0, &mut false, &mut None);
    assert_eq!(active.with(|s| s.term.scrollback().len()), 3);
    assert_eq!(later.with(|s| s.term.scrollback().len()), 1);
    quiet.with(|s| {
        assert!(s.term.selection().is_none());
        assert!(s.term.link_at_point(point).is_none());
        assert!(s.term.scrollback().is_empty());
    });
    let find = x.surfaces.tabs.order[2].find.as_ref().unwrap();
    assert!(find.current_match().is_none() && find.matches.is_empty());
    assert!(find.bar().contains("0/0"));
    assert_eq!(budget.total(), 4 * row);
    x.select_id(2);
    later.with(|s| s.term.advance_at(4, b"\x1b[Hmore\r\nmore\x1b[2S"));
    x.poll_tabs(1, &mut false, &mut None);
    assert_eq!(active.with(|s| s.term.scrollback().len()), 2);
    assert_eq!(budget.total(), 5 * row);
    x.retire(1); // The reader can still hold the old state while tab 2 moves to position 1.
    assert_eq!(budget.total(), 3 * row);
    later.with(|s| {
        s.term.resize(80, 25);
        assert_eq!(budget.total(), s.term.scrollback().charge());
        s.term.advance(b"\x1b[3J");
    });
    assert_eq!(budget.total(), 0);
}

fn desktop(starter: &dyn Starter) -> Launchers<'_> {
    Launchers {
        shell: starter,
        wsl: starter,
        ssh: starter,
        telnet: starter,
    }
}

/// A window whose console runs in `tab`, and no session yet.
fn with_console(tab: Tab) -> Xiu<()> {
    let mut x = empty_ui(WakeSender::new((), |_, _| true));
    x.surfaces.attempted = true;
    x.surfaces.front = Front::Tab;
    x.surfaces.attach(tab);
    x.transfer_owner();
    x
}

#[test]
fn the_console_has_no_tab_and_stays_when_a_tab_is_closed_and_when_the_last_one_goes() {
    let h = Harness::numbered(CONSOLE, Kind::Linux);
    let mut x = with_console(h.tab);
    let absent = OnceStarter::unavailable();
    let host = desktop(&absent);
    let tabs = |x: &Xiu<()>| x.surfaces.tabs.order.len();
    assert_eq!((tabs(&x), x.surfaces.active_id()), (0, CONSOLE));

    // Nothing that closes a tab closes it.
    let mut close = stroke("KeyW", "W");
    close.mods = ModifiersState::CONTROL | ModifiersState::SHIFT;
    assert_eq!(x.route_stroke(&close, false, false), TabKey::Close);
    type Closing<'a> = &'a dyn Fn(&mut Xiu<()>);
    let ways: [Closing; 3] = [
        &|x| assert!(!x.request_next_close(CloseTarget::Tab)),
        &|x| x.tab_request(TabRequest::Close(None), true, &host),
        &|x| x.close_child(CONSOLE),
    ];
    for way in ways {
        x.surfaces.message = None;
        way(&mut x);
        assert_eq!(
            x.surfaces.message.as_deref(),
            Some("The console stays as long as the window")
        );
        let tab = x.surfaces.tabs.as_ref().unwrap();
        assert_eq!((tab.id, tab.status()), (CONSOLE, None));
    }
    assert!(h.closed.try_recv().is_err());

    // The first session is number 1, and it stands before the console.
    let (starter, _ports) = stand_in(Kind::Linux, std::io::sink());
    x.open_address("shell://", false, true, &desktop(&starter));
    assert_eq!((tabs(&x), x.surfaces.active_id()), (1, 1));
    x.tab_request(TabRequest::Console, true, &host);
    assert_eq!(x.surfaces.active_id(), CONSOLE);
    x.tab_request(Select(1), true, &host);
    assert_eq!(x.surfaces.active_id(), 1);
    // It goes, and the console is in front. The window does not close.
    x.close_child(1);
    let closed = x.poll_tabs(6000, &mut false, &mut None).unwrap();
    assert_eq!(closed, (1, CloseTarget::Tab));
    x.retire(1);
    assert_eq!((tabs(&x), x.surfaces.active_id()), (0, CONSOLE));
    assert_eq!(x.surfaces.front, Front::Tab);
    assert!(!x.window_closing() && h.closed.try_recv().is_err());

    // Its shell ends: Enter starts another, in the same place.
    h.output.send(Vec::new()).unwrap();
    h.exit.send(xiu_pty::Ended::Exit(0)).unwrap();
    while !x.surfaces.tabs.as_ref().unwrap().ended() {
        recv(&h.wakes);
        x.tab_wake(CONSOLE);
    }
    assert_eq!(x.surfaces.tabs.console_info().state, "ended");
    let (again, _ports) = stand_in(Kind::Linux, std::io::sink());
    assert!(x.program_stroke(0, &stroke("Enter", "Enter")));
    x.retry_start(&desktop(&again));
    assert_eq!(again.calls(), 1);
    assert_eq!(x.surfaces.tabs.console_info().state, "running");
    assert_eq!((tabs(&x), x.surfaces.active_id()), (0, CONSOLE));
}

/// Closing the window asks nothing, whatever its tab runs. Each kind of tab gets Ctrl+C first. The idle one is closed
/// at once and the busy one as soon as its program has ended; what Xiu cannot see into, or what ignores Ctrl+C, is
/// closed when the time is over and not before. Nothing is ended by force, and the window's end is never later than
/// four seconds after it was asked for.
#[test]
fn quitting_asks_nothing_and_closes_every_kind_of_tab_within_the_limit() {
    use crate::tab::tests::Harness;
    use std::sync::atomic::Ordering;
    use std::time::Duration;
    let process = |pid, name: &str, idle_helper| xiu_pty::Proc {
        pid,
        name: name.into(),
        idle_helper,
    };
    let shell = || process(71, "shell", false);
    let busy = || Some(vec![shell(), process(72, "editor", false)]);
    let helped = Some(vec![shell(), process(72, "zeta", true)]);
    // What runs, the program of the tab, when that ends by itself, and when the tab is closed (half seconds).
    for (case, running, profile, ends, closed) in [
        ("idle", Some(vec![shell()]), "shell", None, 0),
        ("idle with a helper", helped, "shell", None, 0),
        ("busy", busy(), "shell", Some(2), 2),
        ("ignores Ctrl+C", busy(), "shell", None, 6),
        ("opaque", Some(vec![shell()]), "ssh", None, 6),
        ("opaque, and gone", Some(vec![shell()]), "ssh", Some(1), 1),
        ("unreadable", None, "shell", None, 6),
    ] {
        let mut h = Harness::new(Kind::Linux);
        *h.running.lock().unwrap() = running;
        h.tab.profile = profile.into();
        let mut x = ui(h.tab);
        assert!(x.quits(CloseTarget::Window), "{case}");
        assert!(x.surfaces.widget().is_none(), "{case} was asked about");
        assert_eq!(recv(&h.writes), [3], "{case}");
        let begun = x.started.elapsed();
        let mut plan = x.shutdown.take().unwrap();
        for half in 0..closed {
            if ends == Some(half) {
                *h.running.lock().unwrap() = Some(Vec::new());
            }
            let at = begun + Duration::from_millis(500) * half;
            assert!(plan.tick(at).is_some(), "{case}");
            assert!(h.closed.try_recv().is_err(), "{case} at {half}");
        }
        if ends == Some(closed) {
            *h.running.lock().unwrap() = Some(Vec::new());
        }
        let at = begun + Duration::from_millis(500) * closed;
        assert!(plan.tick(at).is_some(), "{case}");
        recv(&h.closed);
        assert_eq!(plan.tick(at + Duration::from_secs(1)), None, "{case}");
        assert_eq!(h.forced.load(Ordering::SeqCst), 0, "{case}");
    }
}

/// What a person changed last is on the disk before the window goes: nothing comes after that would keep it.
#[test]
fn quitting_keeps_the_settings_and_the_place_of_the_window() {
    let mut x = ui(Harness::new(Kind::Linux).tab);
    let place = xiu_core::WindowPlace {
        x: 10,
        y: 20,
        w: 900,
        h: 600,
        maximised: false,
        dpi: 96,
    };
    x.tracker.set(PlaceTracker::new(Some(place)));
    let shell = x.shell.as_mut().unwrap();
    shell.choose_asks_to_quit(false);
    shell.opened_by_hand(xiu_core::recent::Recent::Profile("work".into()));
    assert!(x.quits(CloseTarget::Window));
    assert_eq!(x.store.load_ask_quit().unwrap(), Some(false));
    assert_eq!(x.store.load_recent().unwrap().as_deref(), Some("on p:work"));
    assert_eq!(x.store.load().unwrap(), Some(place));
}

/// The setting brings the question of the whole window back, and one tab's close asks with it and without it.
#[test]
fn the_setting_asks_before_quitting_and_one_tab_always_asks() {
    for asks in [false, true] {
        let h = Harness::new(Kind::Linux);
        *h.running.lock().unwrap() = None;
        let mut x = ui(h.tab);
        x.shell.as_mut().unwrap().set_asks_to_quit(asks);
        assert!(!x.quits(CloseTarget::Tab) && x.shutdown.is_none());
        assert!(!x.request_next_close(CloseTarget::Tab));
        assert_eq!(x.surfaces.owner(), Some(Owner::Tab), "the tab asks");
        x.answer_widget(1, MenuOutcome::Activate(menu::Action::Cancel));
        assert_eq!(x.quits(CloseTarget::Window), !asks);
        assert_eq!(x.shutdown.is_none(), asks);
        if asks {
            assert!(!x.request_next_close(CloseTarget::Window));
            assert_eq!(x.surfaces.owner(), Some(Owner::Window));
            assert!(h.writes.try_recv().is_err() && h.closed.try_recv().is_err());
        }
    }
}

#[test]
fn closing_the_window_asks_for_the_console_s_programs_after_those_of_the_tabs() {
    let h = Harness::numbered(CONSOLE, Kind::Linux);
    *h.running.lock().unwrap() = None;
    let mut x = with_console(h.tab);
    let (starter, _ports) = stand_in(Kind::Linux, std::io::sink());
    x.open_address("shell://", false, true, &desktop(&starter));
    // Also with the console in front the tabs go first.
    x.select_id(CONSOLE);
    assert!(!x.request_next_close(CloseTarget::Window));
    assert_eq!(
        x.poll_tabs(6000, &mut false, &mut None),
        Some((1, CloseTarget::Window))
    );
    x.retire(1);
    assert!(!x.request_next_close(CloseTarget::Window));
    assert_eq!(x.surfaces.owner(), Some(Owner::Window));
    assert_eq!(x.surfaces.active_id(), CONSOLE);
    assert_eq!(x.surfaces.widget().unwrap().title_lines[0], "Console");
    x.answer_widget(6001, MenuOutcome::Activate(menu::Action::Cancel));
    assert!(!x.window_closing() && h.closed.try_recv().is_err());
    // With a shell that waits there is nothing to ask, and the window can go.
    *h.running.lock().unwrap() = Some(Vec::new());
    assert!(!x.request_next_close(CloseTarget::Window));
    recv(&h.closed);
    assert_eq!(
        x.poll_tabs(12000, &mut false, &mut None),
        Some((CONSOLE, CloseTarget::Window))
    );
    x.retire(CONSOLE);
    assert!(x.request_next_close(CloseTarget::Window));
}

#[test]
fn the_window_starts_its_console_and_a_named_profile_opens_in_front_of_it() {
    let ssh = ["new lab ssh://dev@node.test", "set lab default on"];
    let cases: [(&[&str], _, &[&str], u64); 5] = [
        (&["set default size 20"], (1, 0, 0), &[], CONSOLE),
        (
            &["new w wsl://", "set w default on", "set w size 20"],
            (0, 1, 0),
            &[],
            CONSOLE,
        ),
        // It is no shell of this computer: a session, as it always was. The console looks like it.
        (&[ssh[0], ssh[1], "set lab size 20"], (1, 0, 1), &["lab"], 1),
        (
            &["set default size 20", "set default startup default"],
            (2, 0, 0),
            &["default"],
            1,
        ),
        (
            &[
                "set default size 20",
                "new w wsl://",
                "set default startup w,default",
            ],
            (2, 1, 0),
            &["w", "default"],
            1,
        ),
    ];
    for (commands, calls, titles, front) in cases {
        let mut x = with_profiles(commands);
        let some = || Turns::new((0..2).map(|_| stand_in(Kind::Linux, std::io::sink()).0));
        let (shell, wsl, ssh) = (some(), some(), some());
        x.startup(&Launchers {
            shell: &shell,
            wsl: &wsl,
            ssh: &ssh,
            telnet: &ssh,
        });
        let started = (shell.calls(), wsl.calls(), ssh.calls());
        assert_eq!(started, calls, "{commands:?}");
        let order = x.surfaces.tabs.order.iter();
        let order: Vec<_> = order.map(|s| s.title()).collect();
        assert_eq!(order, titles, "{commands:?}");
        assert_eq!(x.surfaces.active_id(), front, "{commands:?}");
        assert_eq!(x.surfaces.message, None, "{commands:?}");
        assert_eq!(x.surfaces.tabs.console_info().state, "running");
        x.select_id(CONSOLE);
        assert_eq!(x.surfaces.console().unwrap().size, 20, "{commands:?}");
    }
}

#[test]
fn the_console_has_the_look_of_a_default_profile_on_another_computer_and_nothing_else_of_it() {
    let mut x = with_profiles(&[
        "new lab ssh://dev@node.test",
        "set lab default on",
        "set lab scheme mystify",
        "set lab folder /over/there",
        "set lab args -4",
    ]);
    let (shell, _shell) = stand_in(Kind::Linux, std::io::sink());
    let (ssh, _ssh) = stand_in(Kind::Linux, std::io::sink());
    x.startup(&Launchers {
        shell: &shell,
        wsl: &shell,
        ssh: &ssh,
        telnet: &ssh,
    });
    x.select_id(CONSOLE);
    let shell = x.shell.as_ref().unwrap();
    assert_eq!(x.surfaces.scheme(shell), Some("mystify"));
    let console = x.surfaces.tabs.current().unwrap();
    let profile = console.profile.as_ref().unwrap();
    assert_eq!(
        (profile.url.as_str(), profile.folder.as_str()),
        ("shell://", "")
    );
    assert!(profile.args.is_empty());
    assert_eq!(console.failure, None);
    assert_eq!(x.surfaces.tabs.console_info().url, "shell://");
    assert_ne!(x.surfaces.tabs.console_info().title, "lab");
}

#[test]
fn the_keys_of_the_console_and_of_root_work_during_a_search_and_while_marking() {
    let ways: [fn(&mut Xiu<()>); 2] = [Xiu::open_find, Xiu::start_mark];
    for (i, begin) in ways.into_iter().enumerate() {
        let mut x = ui(Harness::new(Kind::Linux).tab);
        begin(&mut x);
        assert!(
            x.surfaces.find.is_some() || x.surfaces.mark.is_some(),
            "{i}"
        );
        for (code, logical, mods, want) in [
            (
                "Home",
                "Home",
                ModifiersState::CONTROL | ModifiersState::ALT,
                TabKey::Console,
            ),
            (
                "KeyX",
                "X",
                ModifiersState::CONTROL | ModifiersState::SHIFT,
                TabKey::Commands,
            ),
        ] {
            let mut key = stroke(code, logical);
            key.mods = mods;
            assert_eq!(x.route_stroke(&key, false, false), want, "{i}");
        }
    }
}

#[test]
fn a_session_that_a_command_opened_before_the_window_was_seen_stays_in_front() {
    let mut x = with_profiles(&["set default startup default"]);
    x.shell.as_mut().unwrap().set_overlay(false);
    let some = || Turns::new((0..3).map(|_| stand_in(Kind::Linux, std::io::sink()).0));
    let shell = some();
    let host = desktop(&shell);
    x.open_address("shell://", false, false, &host);
    assert!(x.shown(), "a new session is seen");
    x.shell.as_mut().unwrap().set_overlay(false);
    x.startup(&host);
    assert_eq!(shell.calls(), 1);
    assert_eq!(x.surfaces.tabs.console_info().state, "not started");
    x.shell.as_mut().unwrap().set_overlay(true);
    x.startup(&host);
    assert_eq!(shell.calls(), 2, "the console, and not the list");
    assert_eq!(x.surfaces.tabs.console_info().state, "running");
    assert_eq!(x.surfaces.tabs.order.len(), 1);
    assert_eq!(x.surfaces.active_id(), 1);
}

#[test]
fn root_and_the_console_are_reached_by_commands_and_keys() {
    let mut x = with_console(Harness::numbered(CONSOLE, Kind::Linux).tab);
    let (starter, _ports) = stand_in(Kind::Linux, std::io::sink());
    let host = desktop(&starter);
    x.open_address("shell://", false, true, &host);
    run(&mut x, "console", &host);
    assert_eq!(x.surfaces.active_id(), CONSOLE);
    x.tab_request(TabRequest::Root, false, &host);
    assert_eq!(x.surfaces.active_id(), ROOT);
    // From Root one comes back to where one was, either way.
    for backwards in [false, true] {
        x.select_id(ROOT);
        x.cycle(backwards, true);
        assert_eq!(x.surfaces.active_id(), CONSOLE);
    }
    x.switch_root();
    assert_eq!(x.surfaces.active_id(), ROOT);
    x.switch_root();
    assert_eq!(x.surfaces.active_id(), CONSOLE);
    // The console is listed as number 0, and that chooses, names and does not close it.
    run(&mut x, "tab list", &host);
    let shell = x.shell.as_ref().unwrap();
    let rows = shell.lines().map(|l| l.text.clone()).collect::<Vec<_>>();
    let listed = &rows[rows.len() - 2..];
    assert!(listed[0].trim_start().starts_with("0  "), "{rows:?}");
    assert!(listed[1].trim_start().starts_with("1  "), "{rows:?}");
    run(&mut x, "tab 1", &host);
    assert_eq!(x.surfaces.active_id(), 1);
    run(&mut x, "tab 0", &host);
    assert_eq!(x.surfaces.active_id(), CONSOLE);
    x.tab_request(Rename(0, "mine".into()), true, &host);
    assert_eq!(x.surfaces.tabs.console_info().title, "mine");
    assert_ne!(x.surfaces.tabs.order[0].title(), "mine");
    x.tab_request(TabRequest::Close(Some(0)), true, &host);
    let said = x.surfaces.message.as_deref();
    assert_eq!(said, Some("The console stays as long as the window"));
    // The name that was typed for a tab that went meanwhile is not the console's.
    x.name_tab(99, "lost".into(), &host);
    assert_eq!(x.surfaces.message.as_deref(), Some("Tab unknown"));
    assert_eq!(x.surfaces.tabs.console_info().title, "mine");
}

/// Settings in which somebody has the shell on.
struct ShellOn;

impl xiu_core::state::PlaceStore for ShellOn {
    fn load(&self) -> std::io::Result<Option<xiu_core::WindowPlace>> {
        Ok(None)
    }

    fn save(&self, _: &xiu_core::WindowPlace) -> std::io::Result<()> {
        Ok(())
    }

    fn load_scheme(&self) -> std::io::Result<Option<String>> {
        Ok(None)
    }

    fn save_scheme(&self, _: &str) -> std::io::Result<()> {
        Ok(())
    }

    fn load_shell(&self) -> std::io::Result<Option<bool>> {
        Ok(Some(true))
    }
}

/// A window as `Xiu::open` leaves it.
fn opened(commands: &[&str], shell_on: bool) -> Xiu<()> {
    let mut x = with_profiles(commands);
    if shell_on {
        x.store = std::rc::Rc::new(ShellOn);
    }
    x.shell.as_mut().unwrap().set_overlay(false);
    x.start_text();
    x
}

#[test]
fn a_window_starts_with_its_row_and_shows_the_shell_when_asked() {
    let (starter, _ports) = stand_in(Kind::Linux, std::io::sink());
    let host = desktop(&starter);
    // Settings that say nothing of it: an old file, or none.
    let mut x = opened(&["set default size 20"], false);
    x.startup(&host);
    assert!(!x.shown() && !x.surfaces.attempted);
    assert_eq!(starter.calls(), 0, "the shell waits until it is seen");
    // With pages the first tab is one on which a session is picked, and that is in front.
    let front = if cfg!(feature = "page") {
        (1, 1)
    } else {
        (CONSOLE, ROOT)
    };
    let marked = x.surfaces.marked(x.shown());
    assert_eq!((x.surfaces.active_id(), marked), front, "λ is not red");
    assert!(x.tip().unwrap().contains("Ctrl+Shift+`"));
    // λ brings it up, it starts, and nobody is told how again.
    x.use_bar(Bar::Select(CONSOLE), &host);
    x.startup(&host);
    assert!(x.shown() && x.tab_visible());
    assert_eq!((starter.calls(), x.surfaces.active_id()), (1, CONSOLE));
    assert_eq!(x.surfaces.marked(x.shown()), CONSOLE);
    x.shell.as_mut().unwrap().set_overlay(false);
    assert_eq!(x.tip(), None);
    x.start_text();
    assert_eq!((x.shown(), x.tip()), (false, None), "the next start");

    // The circle and its keys are one way.
    let mut x = opened(&["set default size 20"], false);
    x.switch_overlay();
    assert!(x.shown() && x.surfaces.front == Front::Tab);
    assert_eq!(x.store.load_tip().unwrap(), Some(false));

    // Who wants the shell on has it, and so has who names a profile for the start.
    let mut x = opened(&["set default size 20"], true);
    assert!(x.shown());
    x.switch_overlay();
    assert!(x.tip().is_some(), "it was never brought up by hand");
    x.shell.as_mut().unwrap().set_overlay(true);
    assert_eq!(x.tip(), None, "nobody needs it while the text is shown");
    // The row is looked after either way, but not in a window that is not seen.
    for shown in [true, false] {
        x.shell.as_mut().unwrap().set_overlay(shown);
        assert!(x.row_seen(true) && !x.row_seen(false));
    }
    let x = opened(&["set default startup default"], false);
    assert!(x.shown());
}

#[test]
fn a_program_that_shows_the_text_does_not_end_the_tip() {
    use xiu_command::Context;
    let (starter, _ports) = stand_in(Kind::Linux, std::io::sink());
    let host = desktop(&starter);
    for (local, kept) in [(false, None), (true, Some(false))] {
        let mut x = opened(&["set default size 20"], false);
        x.shell.as_mut().unwrap().request_tab(Select(0));
        x.dispatch_tabs(local, &host);
        assert!(x.shown());
        assert_eq!(x.store.load_tip().unwrap(), kept);
        x.shell.as_mut().unwrap().set_overlay(false);
        assert_eq!(x.tip().is_some(), !local);
    }
}

/// The text goes, and the question of a paste stays: its keys that reach the program do so no longer, and who
/// chooses to paste sees the text again.
#[test]
fn a_paste_question_over_hidden_text_sends_nothing_unseen() {
    use menu::{Action, MenuOutcome};
    let h = Harness::new(Kind::Linux);
    let mut x = ui(h.tab);
    x.clipboard.writes = Some(vec!["one\ntwo".into()]);
    x.paste_in_tab(0, "one\ntwo");
    let mut interrupt = stroke("KeyC", "c");
    interrupt.mods = ModifiersState::CONTROL;
    let mut paste = stroke("KeyV", "V");
    paste.mods = ModifiersState::CONTROL | ModifiersState::SHIFT;
    assert_eq!(
        x.route_stroke(&interrupt, false, false),
        TabKey::InterruptPaste
    );
    assert_eq!(x.route_stroke(&paste, false, false), TabKey::Paste);
    x.shell.as_mut().unwrap().set_overlay(false);
    x.sync_surfaces();
    assert!(x.surfaces.widget().is_some());
    for key in [&interrupt, &paste] {
        assert_eq!(x.route_stroke(key, false, false), TabKey::Widget);
    }
    assert!(h.writes.try_recv().is_err());
    x.answer_widget(1, MenuOutcome::Activate(Action::Paste));
    assert!(x.tab_visible());
    assert_eq!(recv(&h.writes), b"one\rtwo");
}

#[test]
fn root_that_is_asked_for_first_stays_in_front_of_the_console_that_starts() {
    let (starter, _ports) = stand_in(Kind::Linux, std::io::sink());
    let host = desktop(&starter);
    let mut x = opened(&["set default size 20"], false);
    x.switch_root();
    x.startup(&host);
    assert_eq!((starter.calls(), x.surfaces.active_id()), (1, ROOT));
    x.switch_root();
    assert_eq!(x.surfaces.active_id(), CONSOLE);
}

#[test]
fn while_the_text_is_hidden_the_row_works_and_the_shell_gets_nothing() {
    let (starter, _ports) = stand_in(Kind::Linux, std::io::sink());
    let host = desktop(&starter);
    let hide = |x: &mut Xiu<()>| {
        x.shell.as_mut().unwrap().set_overlay(false);
        x.sync_surfaces();
        assert!(!x.shown());
    };
    let h = Harness::numbered(CONSOLE, Kind::Linux);
    let mut x = with_console(h.tab);
    x.open_address("shell://", false, true, &host);
    // The tab in front, another one and λ: each is shown.
    for id in [1, 1, CONSOLE, CONSOLE, 1] {
        hide(&mut x);
        x.use_bar(Bar::Select(id), &host);
        assert!(x.tab_visible(), "{id}");
        assert_eq!(x.surfaces.active_id(), id);
    }
    // So do the commands and the next tab.
    for (request, id) in [
        (Select(1), 1),
        (Select(0), CONSOLE),
        (TabRequest::Next, 1),
        (TabRequest::Console, CONSOLE),
        (TabRequest::Root, ROOT),
    ] {
        hide(&mut x);
        x.tab_request(request, true, &host);
        assert_eq!((x.shown(), x.surfaces.active_id()), (true, id));
    }
    // Root that is hidden is shown, and not left.
    hide(&mut x);
    x.switch_root();
    assert_eq!((x.shown(), x.surfaces.active_id()), (true, ROOT));
    // A name that is wrong shows nothing.
    hide(&mut x);
    x.tab_request(Select(9), true, &host);
    assert!(!x.shown());

    // A new tab is asked for in the row, with the text still hidden, and what is typed goes into the line.
    x.select_id(CONSOLE);
    x.use_bar(Bar::NewTab, &host);
    x.sync_surfaces();
    assert!(!x.shown() && x.surfaces.address.is_some());
    assert!(x.ime_enabled(xiu_term::layout::Layout::System, false));
    let mut a = stroke("KeyA", "a");
    a.text = Some("a".into());
    assert_eq!(x.route_stroke(&a, false, false), TabKey::Address);
    x.address_key(&a, &host);
    assert_eq!(x.surfaces.address.as_ref().unwrap().edit.text(), "a");
    x.address_key(&stroke("Escape", "Escape"), &host);
    assert!(x.surfaces.address.is_none() && !x.shown());
    // Without it nothing that is typed, pasted or composed arrives anywhere.
    for (code, name) in [("KeyA", "a"), ("Enter", "Enter"), ("KeyV", "v")] {
        let mut key = stroke(code, name);
        key.text = (name == "a").then(|| "a".into());
        assert_eq!(x.route_stroke(&key, false, false), TabKey::Consumed);
    }
    assert!(!x.ime_enabled(xiu_term::layout::Layout::System, false));
    x.ime_event(Ime::Commit("か".into()));
    assert!(h.writes.try_recv().is_err());
    assert_eq!(x.shell.as_ref().unwrap().input().0, "");

    // Closing a tab behind it does not show the text.
    x.use_bar(Bar::Close(1), &host);
    let closed = x.poll_tabs(6000, &mut false, &mut None);
    assert_eq!(closed, Some((1, CloseTarget::Tab)));
    x.retire(1);
    assert!(!x.shown() && x.surfaces.tabs.order.is_empty());
    // A session that opens is seen.
    let (again, _ports) = stand_in(Kind::Linux, std::io::sink());
    x.open_address("shell://", false, true, &desktop(&again));
    assert!(x.tab_visible());
}

#[test]
fn the_first_line_says_the_title_of_the_program_else_the_name() {
    let h = Harness::new(Kind::Linux);
    let mut x = ui(h.tab);
    let slot = x.surfaces.tabs.current_mut().unwrap();
    slot.set_program(Some("zeta"));
    assert_eq!(x.front_title(), "zeta");
    let set = |x: &mut Xiu<()>, title: &str| {
        x.surfaces.tabs.as_mut().unwrap().title = title.into();
    };
    set(&mut x, "~/src  \u{1b}[31m\u{202e}make\n");
    let title = x.front_title();
    assert!(title.starts_with("~/src") && title.contains("make"));
    assert!(!title.chars().any(|c| c.is_control() || c == '\u{202e}'));
    // Hidden it is the same, and it follows what is in front.
    x.shell.as_mut().unwrap().set_overlay(false);
    assert_eq!(x.front_title(), title);
    x.select_id(ROOT);
    assert_eq!(x.front_title(), "Commands of Xiu");
    x.select_id(CONSOLE);
    assert_eq!(x.front_title(), "Shell");
    x.select_id(1);
    set(&mut x, "  ");
    assert_eq!(x.front_title(), "zeta");
}

fn run(x: &mut Xiu<()>, line: &str, host: &Launchers<'_>) {
    x.select_id(ROOT);
    let shell = x.shell.as_mut().unwrap();
    x.surfaces.tabs.tell(shell);
    commands::key(&mut x.keyboard, shell, Key::Text(line.into()), 0);
    commands::key(&mut x.keyboard, shell, Key::Enter, 1);
    x.dispatch_editor_tabs(&stroke("Enter", "Enter"), host);
    assert!(x.shell.as_mut().unwrap().take_tab().is_none());
}

fn with_profiles(commands: &[&str]) -> Xiu<()> {
    let mut x = crate::window::tests::empty_ui(WakeSender::new((), |_, _| true));
    let shell = x.shell.as_mut().unwrap();
    shell.set_schemes(&[("ball", "ball"), ("mystify", "lines")], Some("ball"));
    for line in commands {
        // The root command parser keeps a setting's entire value together.
        let args = line.splitn(4, ' ').map(String::from).collect::<Vec<_>>();
        shell.profile_command(&args).unwrap();
    }
    let saved = shell.take_profile_change().unwrap();
    shell.restore_profiles(xiu_core::profiles::Profiles::decode(&saved.encode()).unwrap());
    x
}

#[test]
fn profile_scheme_overrides_stored_window_choice_but_respects_animation_switch() {
    use xiu_core::cli::{Command, parse};
    let mut x = with_profiles(&["set default scheme mystify", "set default font Test Mono"]);
    x.surfaces.tabs.fonts.insert("test mono".into());
    x.store.save_scheme("ball").unwrap();
    let Command::Window { animation, .. } = parse(["--no-animation"], true).unwrap() else {
        panic!()
    };
    let shell = x.shell.as_mut().unwrap();
    shell.set_animation(animation);
    crate::schemes::start(shell, &crate::schemes::registry(), x.store.as_ref());
    let (starter, _child) = stand_in(Kind::Linux, std::io::sink());
    x.startup(&desktop(&starter));
    assert_eq!(x.surfaces.message, None);
    assert_eq!(
        x.surfaces.scheme(x.shell.as_ref().unwrap()),
        Some("mystify")
    );
    assert_eq!(x.animation_time(os::VisualPreferences::default()), None);
    x.select_id(ROOT);
    assert_eq!(x.surfaces.scheme(x.shell.as_ref().unwrap()), Some("ball"));
}

#[test]
fn restored_settings_survive_missing_shell_and_retry_with_one_notice() {
    use xiu_core::profiles::Profiles;
    use xiu_term::layout::Layout;
    let row = "work\tshell://\tprojects\tgerman\tice\t2\toff";
    let old = format!("1\twork\t\n{row}");
    let style = "\tMissing Xiu Family\t21\t150\t2\t7";
    let full = format!("3\twork\twork\n{row}\t-i{style}\tfuture=keep");
    for (raw, size, warning) in [
        (old, 16, ""),
        (format!("1+args\twork\t\n{row}\t-i\tfont-size=18"), 18, ""),
        (format!("2\twork\t\n{row}{style}"), 21, "font unavailable"),
        (format!("\u{feff}{full}"), 21, "unknown keys"),
        (full.replace("\t21\t", "\tbad\t"), 16, "size, unknown keys"),
    ] {
        let mut x = crate::window::tests::empty_ui(WakeSender::new((), |_, _| true));
        let shell = x.shell.as_mut().unwrap();
        shell.restore_profiles(Profiles::decode(&raw).unwrap());
        assert!(shell.take_profile_change().is_none());
        let absent = OnceStarter::unavailable();
        x.startup(&desktop(&absent));
        x.startup(&desktop(&absent));
        // The default profile is the console's. Named for the start, it opens in a tab as well.
        let named = raw.contains("3\twork\twork");
        assert_eq!(x.surfaces.tabs.order.len(), usize::from(named));
        assert_eq!(absent.calls(), 1 + usize::from(named));
        for slot in x.surfaces.tabs.slots() {
            assert_eq!((slot.title(), slot.console.size), ("work", size));
        }
        assert_eq!(x.surfaces.front, Front::Root);
        x.select_id(if named { 1 } else { CONSOLE });
        x.retry_start(&desktop(&absent));
        let (available, _ports) = stand_in(Kind::Linux, std::io::sink());
        x.retry_start(&desktop(&available));
        assert_eq!(available.calls(), 1);
        assert_eq!(x.surfaces.console().unwrap().size, size);
        assert_eq!(x.surfaces.tabs.current().unwrap().state(), "running");
        assert_eq!(x.key_state(0).0, Layout::German);
        let args = available.args.lock().unwrap();
        assert_eq!(args.contains(&"-i".to_string()), raw.contains("\t-i"));
        x.surfaces.tabs.as_ref().unwrap().state.with(|s| {
            assert_eq!(s.term.default_colors().0, [201, 233, 255]);
            s.term.advance(b"\x1b[4S");
            assert_eq!(s.term.scrollback().len(), 2);
        });
        x.select_id(ROOT);
        let shell = x.shell.as_mut().unwrap();
        let text = x
            .keyboard
            .view(shell, 0)
            .rows
            .into_iter()
            .map(|r| r.text)
            .collect::<Vec<_>>()
            .join("\n");
        assert_eq!(text.matches("could not start").count(), 1, "{text}");
        if !warning.is_empty() {
            assert_eq!(text.matches(warning).count(), 1, "{text}");
        } else {
            assert!(!text.contains("Ignored profile"));
        }
        if raw.contains("future=keep") {
            shell
                .profile_command(&["set", "work", "padding", "8"].map(String::from))
                .unwrap();
            assert!(
                shell
                    .take_profile_change()
                    .unwrap()
                    .encode()
                    .ends_with("future=keep")
            );
        }
    }
}

#[test]
fn live_console_follows_the_profile_but_zoom_and_launch_belong_to_each_tab() {
    use xiu_core::grid::{ConsoleStyle, MAX_SIZE, MIN_SIZE};
    let mut x = with_profiles(&[
        "new tools",
        "set tools font Consolas",
        "set tools size 20",
        "set tools line-height 1.4",
        "set tools letter-spacing 2",
        "set tools padding 12",
    ]);
    let (a, _a) = stand_in(Kind::Conpty, std::io::sink());
    let (b, _b) = stand_in(Kind::Linux, std::io::sink());
    x.open_profile("tools", true, &desktop(&a));
    x.open_profile("tools", true, &desktop(&b));
    let expected = Console {
        font: Some("Consolas".into()),
        size: 20,
        style: ConsoleStyle {
            line_height: 140,
            letter_spacing: 2,
            padding: 12,
        },
    };
    assert_eq!(x.surfaces.console(), Some(&expected));
    let mut key = stroke("Equal", "=");
    key.mods = ModifiersState::CONTROL;
    let TabKey::Font(action) = x.route_stroke(&key, false, false) else {
        panic!("font key reached the program")
    };
    x.surfaces.zoom(action);
    assert_eq!(x.surfaces.console().unwrap().size, 21);
    x.select_id(1);
    key.mods = ModifiersState::empty();
    key.pressed = false;
    assert_eq!(x.route_stroke(&key, false, false), TabKey::Consumed);
    assert_eq!(x.surfaces.console(), Some(&expected));
    assert!(x.shell.as_mut().unwrap().take_profile_change().is_none());
    x.select_id(ROOT);
    x.surfaces.zoom(FontKey::Larger);
    assert_eq!(x.surfaces.console(), None);
    x.select_id(2);
    assert_eq!(x.surfaces.console().unwrap().size, 21);
    for (key, limit) in [(FontKey::Smaller, MIN_SIZE), (FontKey::Larger, MAX_SIZE)] {
        for _ in 0..=MAX_SIZE {
            x.surfaces.zoom(key);
        }
        assert_eq!(x.surfaces.console().unwrap().size, limit);
    }
    x.surfaces.zoom(FontKey::Reset);
    assert_eq!(x.surfaces.console(), Some(&expected));
    x.surfaces.zoom(FontKey::Smaller);
    x.tab_request(Rename(2, "default".into()), true, &desktop(&b));
    for args in [
        ["set", "tools", "name", "work"],
        ["set", "work", "font", "Lucida Console"],
        ["set", "work", "padding", "5"],
        ["set", "work", "url", "wsl://"],
    ] {
        x.shell
            .as_mut()
            .unwrap()
            .profile_command(&args.map(String::from))
            .unwrap();
    }
    x.sync_surfaces();
    for (id, size) in [(1, 20), (2, 19)] {
        x.select_id(id);
        let console = x.surfaces.console().unwrap();
        assert_eq!(console.size, size);
        assert_eq!(console.font.as_deref(), Some("Lucida Console"));
        assert_eq!(console.style.padding, 5);
        let slot = x.surfaces.tabs.current().unwrap();
        assert_eq!(slot.profile.as_ref().unwrap().url, "shell://");
        assert_eq!(slot.pty.as_ref().unwrap().profile, "test shell");
    }
    x.shell
        .as_mut()
        .unwrap()
        .profile_command(&["set", "work", "size", "24"].map(String::from))
        .unwrap();
    x.sync_surfaces();
    assert_eq!(x.surfaces.console().unwrap().size, 24);
    x.surfaces.zoom(FontKey::Larger);
    x.surfaces.zoom(FontKey::Reset);
    assert_eq!(x.surfaces.console().unwrap().size, 24);
    for args in [
        &["delete", "work"][..],
        &["new", "work"],
        &["set", "work", "size", "10"],
    ] {
        x.shell
            .as_mut()
            .unwrap()
            .profile_command(&args.iter().map(|s| s.to_string()).collect::<Vec<_>>())
            .unwrap();
    }
    x.sync_surfaces();
    assert_eq!(x.surfaces.console().unwrap().size, 24);
    let (c, _c) = stand_in(Kind::Linux, std::io::sink());
    x.open_profile("work", true, &desktop(&c));
    assert_eq!(x.surfaces.console().unwrap().size, 10);
    x.open_address(
        "shell://",
        false,
        true,
        &desktop(&OnceStarter::unavailable()),
    );
    assert_eq!(x.surfaces.console(), Some(&Console::default()));
}

#[test]
fn a_tab_opens_with_its_profile_s_opacity_and_follows_it() {
    let mut x = with_profiles(&["new glass", "set glass opacity 60"]);
    let (a, _a) = stand_in(Kind::Linux, std::io::sink());
    x.open_profile("glass", true, &desktop(&a));
    let own = |x: &Xiu<()>| x.surfaces.tabs.current().unwrap().opacity;
    assert_eq!(own(&x), Some(60));
    for (value, expected) in [("45", Some(45)), ("-", None)] {
        let args = ["set", "glass", "opacity", value].map(String::from);
        x.shell.as_mut().unwrap().profile_command(&args).unwrap();
        x.sync_surfaces();
        assert_eq!(own(&x), expected);
    }
}

#[test]
fn a_profile_s_program_starts_with_its_words_and_a_retry_starts_the_same() {
    let mut x = with_profiles(&[
        "new tools",
        "set tools program htop",
        "set tools args -d 5",
        "set tools folder somewhere",
    ]);
    let absent = OnceStarter::unavailable();
    x.open_profile("tools", true, &desktop(&absent));
    assert_eq!(absent.calls(), 1);
    let slot = x.surfaces.tabs.current().unwrap();
    let told = slot.notice().rows[0].text.clone();
    assert_eq!(told, "htop could not start: it was not found.");
    assert_eq!(slot.title(), "tools");

    // What the profile says later is for later tabs.
    let set = ["set", "tools", "program", "other"].map(String::from);
    x.shell.as_mut().unwrap().profile_command(&set).unwrap();
    let (found, _ports) = stand_in(Kind::Linux, std::io::sink());
    x.retry_start(&desktop(&found));
    assert_eq!(found.program.lock().unwrap().as_deref(), Some("htop"));
    assert_eq!(*found.args.lock().unwrap(), ["-d", "5"]);
    assert_eq!(x.surfaces.tabs.current().unwrap().state(), "running");

    // A plain address is the account's shell, whatever the profiles say.
    let (shell, _ports) = stand_in(Kind::Linux, std::io::sink());
    x.open_address("shell://", false, true, &desktop(&shell));
    assert_eq!(*shell.program.lock().unwrap(), None);
}

#[test]
fn closing_asks_for_a_program_that_runs_and_not_for_a_shell_that_waits() {
    for (named, identity, program, asks) in [
        (true, "htop", "htop", true),
        (true, "zsh", "/usr/bin/zsh", false),
        (true, "docker", "docker", true),
        (false, "odd-shell", "/opt/odd-shell", false),
    ] {
        let mut x = with_profiles(&["new tools", "set tools program made-up"]);
        let (starter, ports) = stand_in(Kind::Linux, std::io::sink());
        let starter = starter.with_identity(identity).with_program(program);
        ports.runs(program.rsplit('/').next().unwrap());
        if named {
            x.open_profile("tools", true, &desktop(&starter));
        } else {
            x.open_address("shell://", false, true, &desktop(&starter));
        }
        let id = x.surfaces.active_id();
        x.close_child(id);
        let asked = x.surfaces.widget().is_some();
        assert_eq!(asked, asks, "{identity}");
    }
}

#[test]
fn failed_start_keeps_its_own_zoom_through_retry() {
    let mut x = with_profiles(&["set default size 23"]);
    x.open_profile("default", true, &desktop(&OnceStarter::unavailable()));
    x.surfaces.zoom(FontKey::Smaller);
    let (a, _a) = stand_in(Kind::Linux, std::io::sink());
    x.retry_start(&desktop(&a));
    assert!(x.surfaces.tabs.as_ref().is_some());
    assert_eq!(x.surfaces.console().unwrap().size, 22);
    x.surfaces.zoom(FontKey::Reset);
    assert_eq!(x.surfaces.console().unwrap().size, 23);
}

#[test]
fn startup_preserves_order_repetitions_and_session_layout_without_changing_root() {
    use xiu_term::layout::Layout;
    let mut x = with_profiles(&[
        "new tools wsl://",
        "set tools layout german",
        "set tools scheme mystify",
        "set default scheme ice",
        "set tools startup tools,default,tools",
    ]);
    let shells = [(), ()].map(|_| stand_in(Kind::Linux, std::io::sink()));
    let shell = Turns::new(shells.map(|(starter, _)| starter));
    let (wsl, _b) = stand_in(Kind::Conpty, std::io::sink());
    let wsl = wsl.with_identity("WSL");
    let host = Launchers {
        wsl: &wsl,
        ..desktop(&shell)
    };
    x.shell.as_mut().unwrap().set_overlay(false);
    x.startup(&host);
    assert_eq!((shell.calls(), wsl.calls()), (0, 0));
    x.shell.as_mut().unwrap().set_overlay(true);
    x.startup(&host);
    x.startup(&host);
    // The console takes the first shell.
    assert_eq!((shell.calls(), wsl.calls()), (2, 2));
    assert_eq!(
        x.surfaces
            .tabs
            .order
            .iter()
            .map(|s| (s.title(), s.state()))
            .collect::<Vec<_>>(),
        [
            ("tools", "running"),
            ("default", "running"),
            ("tools", "failed start")
        ]
    );
    assert!(x.surfaces.message.as_ref().unwrap().contains("Root"));
    assert_eq!(x.surfaces.active_id(), 1);
    assert_eq!(x.key_state(0).0, Layout::German);
    assert_eq!(
        x.surfaces.scheme(x.shell.as_ref().unwrap()),
        Some("mystify")
    );
    x.select_id(2);
    assert_eq!(x.key_state(1).0, Layout::System);
    x.surfaces.tabs.as_ref().unwrap().state.with(|s| {
        assert_eq!(s.term.default_colors().0, [201, 233, 255]);
        assert_eq!(s.term.palette(0), [12, 25, 38]);
    });
    x.select_id(ROOT);
    assert_eq!(x.key_state(2).0, Layout::System);
    assert_eq!(x.surfaces.scheme(x.shell.as_ref().unwrap()), Some("ball"));
    x.select_id(1);
    assert_eq!(x.key_state(3).0, Layout::German);
    x.tab_request(Rename(1, "Local".into()), true, &host);
    assert_eq!(x.surfaces.tabs.current().unwrap().title(), "Local");
    assert_eq!(x.surfaces.tabs.as_ref().unwrap().profile, "WSL");
    let wsl = x.surfaces.tabs.as_ref().unwrap();
    assert!(wsl.link_action("file:///C:/work").is_none());
    assert!(wsl.link_action("file:///mnt/c/work").is_some());
    x.close_child(1);
    let close = x.surfaces.widget().unwrap();
    assert!(close.title_lines.join(" ").contains("WSL"));
}

#[test]
fn a_restored_profile_is_resolved_at_startup_address_and_retry() {
    let mut x = with_profiles(&[
        "new work wsl://",
        "new viewer https://example.org/",
        "new local file://Cargo.toml",
        "set work folder projects",
        "set work default on",
        "set work scheme amber",
    ]);
    let absent = OnceStarter::unavailable();
    let native = desktop(&absent);
    x.ask_address();
    assert!(
        x.surfaces
            .address
            .as_ref()
            .unwrap()
            .prompt(60)
            .contains("URL or profile  |   Enter opens work")
    );
    x.address_key(&stroke("ArrowDown", "ArrowDown"), &native);
    assert!(
        x.surfaces
            .address
            .as_ref()
            .unwrap()
            .prompt(60)
            .contains("work|")
    );
    x.address_key(&stroke("Enter", "Enter"), &native);
    assert_eq!(absent.calls(), 1);
    assert_eq!(x.surfaces.tabs.current().unwrap().state(), "failed start");
    x.shell
        .as_mut()
        .unwrap()
        .profile_command(&["set", "work", "url", "shell://"].map(String::from))
        .unwrap();
    let (available, _ports) = stand_in(Kind::Conpty, std::io::sink());
    x.retry_start(&Launchers {
        wsl: &available,
        ..native
    });
    assert_eq!((absent.calls(), available.calls()), (1, 1));
    assert_eq!(x.surfaces.tabs.current().unwrap().label().url, "wsl://");
    x.surfaces.tabs.as_ref().unwrap().state.with(|s| {
        assert_eq!(s.term.default_colors().0, [255, 209, 132]);
    });
}

#[test]
fn startup_and_commands_have_no_viewer_gesture_but_a_typed_profile_does() {
    let mut x = with_profiles(&["new docs https://example.org/", "set docs default on"]);
    let absent = OnceStarter::unavailable();
    let host = desktop(&absent);
    x.startup(&host);
    x.open_profile("docs", false, &host);
    assert!(x.viewer_actions.is_empty());
    assert!(x.surfaces.tabs.order.is_empty());
    for target in ["missing", "docs", ""] {
        x.ask_address();
        x.ime_event(Ime::Commit(target.into()));
        x.address_key(&stroke("Enter", "Enter"), &host);
        if target == "missing" {
            assert_eq!(x.surfaces.message.as_deref(), Some("Unknown profile"));
        }
    }
    assert_eq!(
        x.viewer_actions,
        vec![ViewerAction::Open("https://example.org/".into()); 2]
    );
    // A page is no shell: the console asked for the account's.
    assert_eq!(absent.calls(), 1);
    let console = x.surfaces.tabs.console_info();
    assert_eq!(
        (console.url.as_str(), console.state),
        ("shell://", "failed start")
    );
}

#[test]
fn ssh_address_profile_and_retry_use_only_resolved_desktop_argv() {
    let mut x = with_profiles(&[
        "new lab ssh://dev@node.test:9771",
        "set lab args -4 -C",
        "set lab default on",
    ]);
    let absent = OnceStarter::unavailable();
    x.open_profile("lab", true, &desktop(&absent));
    assert_eq!(x.surfaces.tabs.current().unwrap().state(), "failed start");
    let (ssh, _ports) = stand_in(Kind::Conpty, std::io::sink());
    let host = Launchers {
        ssh: &ssh,
        ..desktop(&absent)
    };
    x.retry_start(&host);
    assert_eq!((ssh.calls(), absent.calls()), (1, 1));
    let expected = [
        "-F",
        "none",
        "-oStrictHostKeyChecking=ask",
        "-oPreferredAuthentications=publickey",
        "-oIdentityFile=none",
        "-oLogLevel=VERBOSE",
        "-4",
        "-C",
        "-p",
        "9771",
        "--",
        "dev@node.test",
    ];
    assert_eq!(*ssh.args.lock().unwrap(), expected);
    let slot = x.surfaces.tabs.current().unwrap();
    assert_eq!(slot.label().url, "ssh://dev@node.test:9771");
    assert_eq!(slot.label().state, "verifying");
    assert!(!slot.pty.as_ref().unwrap().accepts_input());
    // Neither display names, the simulated root process nor OSC 133 can
    // persuade the closer that it can see remote work.
    x.tab_request(Rename(1, "local".into()), true, &host);
    x.surfaces
        .tabs
        .as_ref()
        .unwrap()
        .state
        .with(|s| s.term.advance(b"\x1b]133;A\x07"));
    x.close_child(1);
    let question = x.surfaces.widget().unwrap();
    assert!(question.title_lines.join(" ").contains("SSH"));
    x.answer_widget(1, MenuOutcome::Activate(menu::Action::Cancel));
    assert!(!x.request_next_close(CloseTarget::Window));
    assert!(
        x.surfaces
            .widget()
            .unwrap()
            .title_lines
            .join(" ")
            .contains("SSH")
    );
    x.answer_widget(2, MenuOutcome::Activate(menu::Action::Cancel));
    let (direct, _ports) = stand_in(Kind::Linux, std::io::sink());
    let host = Launchers {
        ssh: &direct,
        ..desktop(&absent)
    };
    run(&mut x, "open ssh://user@other.test", &host);
    assert_eq!((direct.calls(), absent.calls()), (1, 1));
    assert_eq!(
        &direct.args.lock().unwrap()[6..],
        ["-p", "22", "--", "user@other.test"]
    );
    assert_eq!(
        x.surfaces.tabs.current().unwrap().label().state,
        "verifying"
    );
}

/// By the line, by a command, by a profile and again. What the server does is in the tests of the tab.
#[test]
fn a_telnet_address_opens_its_own_starter_and_says_that_it_is_not_secret() {
    let mut x = with_profiles(&[
        "new router telnet://192.0.2.1:2323",
        "set router args --enter cr --text koi8-r",
    ]);
    let absent = OnceStarter::unavailable();
    let telnet = OnceStarter::unavailable();
    let host = Launchers {
        telnet: &telnet,
        ..desktop(&absent)
    };
    let args = || telnet.args.lock().unwrap().join(" ");
    x.open_profile("router", true, &host);
    assert_eq!(args(), "192.0.2.1 2323 --enter cr --text koi8-r");
    telnet.args.lock().unwrap().clear();
    x.retry_start(&host);
    assert_eq!(args(), "192.0.2.1 2323 --enter cr --text koi8-r");
    run(&mut x, "tab new telnet://box.test", &host);
    assert_eq!(args(), "box.test 23");
    run(&mut x, "open telnet://[::1]:7000", &host);
    assert_eq!(args(), "::1 7000");
    assert_eq!((telnet.calls(), absent.calls()), (4, 0));

    let slot = x.surfaces.tabs.current().unwrap();
    assert_eq!(slot.label().url, "telnet://[::1]:7000");
    assert!(slot.label().not_secret());
    assert_eq!(slot.place(), xiu_render::Place::Remote);
    assert_eq!(slot.remote_host(), Some("::1"));
    let lines = x.surfaces.tab_lines(slot.id).unwrap().join("\n");
    assert!(lines.contains("Not secret"), "{lines}");

    // A login in the address goes nowhere: not to a server, not into the row, not to what is remembered.
    let tabs = x.surfaces.tabs.order.len();
    for address in ["telnet://ada:geheim@box.test", "telnet://ada@box.test"] {
        x.open_text(address, &host);
        let told = x.surfaces.message.take().unwrap();
        assert!(
            told.contains("no password") && !told.contains("geheim"),
            "{told}"
        );
    }
    assert_eq!((telnet.calls(), x.surfaces.tabs.order.len()), (4, tabs));
    let kept = x.store.load_recent().unwrap().unwrap_or_default();
    assert!(!kept.contains("ada"), "{kept}");
    x.open_text("telnet://box.test", &host);
    let kept = x.store.load_recent().unwrap().unwrap_or_default();
    assert!(!kept.contains("geheim"), "{kept}");
}

#[test]
fn both_menus_of_a_telnet_tab_reach_its_server_and_no_other_tab_has_the_row() {
    use crate::window::access::surface_tests::{show, tree};
    use std::io::Read;
    use xiu_core::telnet::Ask;
    let (tab, mut server) = crate::tab::telnet::tests::connected();
    let mut x = empty_ui(WakeSender::new((), |_, _| true));
    x.surfaces.front = Front::Tab;
    x.surfaces.tabs.push("telnet://box.test:2323", "Telnet");
    x.surfaces.attach(tab);
    x.surfaces.access.connect();
    show(&mut x);
    assert_eq!(x.surfaces.tabs.current().unwrap().state(), "connected");
    let told = tree(&x);
    let spoken = "remote, not secret, connected, telnet://box.test:2323";
    assert!(told.nodes.iter().any(|node| node.description == spoken));
    let has = |x: &mut Xiu<()>| {
        let menu = x.surfaces.menu.take().unwrap();
        menu.items.iter().any(|item| item.id == "xiu.telnet")
    };
    x.open_tab_menu(1);
    assert!(has(&mut x));
    x.terminal_menu(0, (0., 0.), None);
    assert!(has(&mut x));
    x.tab_choice(1, menu::Action::Telnet(Ask::Break));
    x.terminal_choice(1, menu::Action::Telnet(Ask::AreYouThere));
    let mut got = [0; 4];
    server.read_exact(&mut got).unwrap();
    assert_eq!(got, [255, 243, 255, 246]);

    let mut x = ui(Harness::new(Kind::Linux).tab);
    x.surfaces.access.connect();
    show(&mut x);
    x.open_tab_menu(1);
    assert!(!has(&mut x));
    x.terminal_menu(0, (0., 0.), None);
    assert!(!has(&mut x));
}

#[test]
fn startup_rechecks_profile_arguments_for_each_starter() {
    let mut x = with_profiles(&[
        "new lab ssh://dev@node.test",
        "set lab args -6",
        "new linux wsl://",
        "set linux args -d Ubuntu",
        "set default args -NoLogo",
        "set default startup default,linux,lab",
    ]);
    let shell = OnceStarter::unavailable();
    let wsl = OnceStarter::unavailable();
    let ssh = OnceStarter::unavailable();
    let host = Launchers {
        wsl: &wsl,
        ssh: &ssh,
        ..desktop(&shell)
    };
    x.startup(&host);
    assert_eq!(*shell.args.lock().unwrap(), ["-NoLogo"]);
    assert_eq!(*wsl.args.lock().unwrap(), ["-d", "Ubuntu"]);
    assert_eq!(
        &ssh.args.lock().unwrap()[6..],
        ["-6", "-p", "22", "--", "dev@node.test"]
    );
    let mut unsafe_profile = x
        .shell
        .as_ref()
        .unwrap()
        .profiles()
        .get("lab")
        .unwrap()
        .clone();
    unsafe_profile.args = vec!["-oStrictHostKeyChecking=no".into()];
    x.open_session(
        &unsafe_profile.url,
        Some(&unsafe_profile),
        false,
        true,
        &host,
    );
    assert_eq!(ssh.calls(), 1);
    assert_eq!(
        x.surfaces.message.as_deref(),
        unsafe_profile.validate_args().err()
    );
}

#[test]
fn ssh_approval_needs_a_focused_fully_presented_question_and_fresh_answer() {
    use crate::tab::tests::UNKNOWN_KEY;
    use menu::{Action, MenuOutcome};
    let h = Harness::ssh(Kind::Linux);
    let mut x = ui(h.tab);
    h.output.send(UNKNOWN_KEY.to_vec()).unwrap();
    recv(&h.wakes);
    x.tab_wake(1);
    let menu = x.surfaces.widget().unwrap();
    assert!(menu.title_lines[0].contains("dev@example.test:22"));
    assert!(menu.title_lines[2].starts_with("SHA256:"));
    assert_eq!(menu.items[menu.focus].action, Action::Cancel);
    let draw = |x: &mut Xiu<()>, viewport| {
        let layout = menu::layout(
            x.surfaces.widget().unwrap(),
            viewport,
            xiu_core::grid::CellSize {
                width: 8,
                height: 16,
            },
            1.0,
            menu::Anchor::Center,
            |_| 1,
        );
        x.widget_pointer.presented(&x.surfaces, Some(layout));
    };
    let allow = MenuOutcome::Activate(Action::TrustSshKey);
    x.answer_widget(0, allow);
    draw(&mut x, (80, 40));
    x.answer_widget(1, allow);
    draw(&mut x, (800, 400));
    x.focused = false;
    x.answer_widget(2, allow);
    x.focused = true;
    x.close_child(1);
    x.answer_widget(3, MenuOutcome::Activate(Action::Cancel));
    x.answer_widget(4, allow);
    assert!(x.surfaces.widget().is_some());
    assert!(h.writes.try_recv().is_err());
    draw(&mut x, (800, 400));
    x.answer_widget(5, allow);
    assert_eq!(
        recv(&h.writes),
        format!("SHA256:{}\r", "A".repeat(43)).as_bytes()
    );
    assert!(x.surfaces.widget().is_none());
    assert!(!x.surfaces.tabs.as_ref().unwrap().accepts_input());
}

#[test]
fn editor_numbers_rename_and_wakes_follow_ids_across_removal() {
    let h = Harness::new(Kind::Linux);
    let mut x = ui(h.tab);
    let (shell, _shell_ports) = stand_in(Kind::Linux, std::io::sink());
    let (wsl, _wsl_ports) = stand_in(Kind::Conpty, std::io::sink());
    let host = Launchers {
        wsl: &wsl,
        ..desktop(&shell)
    };
    run(&mut x, "tab new wsl://", &host);
    assert_eq!((shell.calls(), wsl.calls()), (0, 1));
    let mut held = stroke("Enter", "Enter");
    held.repeat = true;
    assert_eq!(x.route_stroke(&held, false, false), TabKey::Consumed);
    held.pressed = false;
    held.repeat = false;
    assert_eq!(x.route_stroke(&held, false, false), TabKey::Consumed);
    assert_eq!(x.surfaces.active_id(), 2);
    run(&mut x, "open shell://", &host);
    assert_eq!((shell.calls(), wsl.calls()), (1, 1));
    assert_eq!(x.surfaces.active_id(), 3);
    run(&mut x, "tab rename 2 Linux tools", &host);
    run(&mut x, "tab", &host);
    let listing = x.keyboard.view(x.shell.as_ref().unwrap(), 1);
    assert!(
        listing
            .rows
            .iter()
            .any(|r| r.text.contains("2  Linux tools  wsl://  running"))
    );
    run(&mut x, "tab 2", &host);
    assert_eq!(x.surfaces.active_id(), 2);
    assert_eq!(
        x.surfaces.tabs.current().unwrap().label().title,
        "Linux tools"
    );
    run(&mut x, "tab prev", &host);
    assert_eq!(x.surfaces.active_id(), 1);
    run(&mut x, "tab prev", &host);
    assert_eq!(x.surfaces.active_id(), 3);
    run(&mut x, "tab next", &host);
    assert_eq!(x.surfaces.active_id(), 1);
    x.retire(2);
    run(&mut x, "tab 2", &host);
    assert_eq!(x.surfaces.active_id(), 3);
    assert!(x.surfaces.get_mut(2).is_none());
    x.surfaces
        .get_mut(1)
        .unwrap()
        .state
        .with(|s| s.term.advance(b"\x1b]2;first\x07"));
    x.tab_wake(2);
    assert!(x.surfaces.get_mut(1).unwrap().title.is_empty());
    x.tab_wake(1);
    assert_eq!(x.surfaces.get_mut(1).unwrap().title, "first");
    assert_eq!(x.surfaces.active_id(), 3);
    run(&mut x, "open shell://", &host);
    assert_eq!(x.surfaces.active_id(), 4);
    assert_eq!(
        x.surfaces.tabs.current().unwrap().label().state,
        "failed start"
    );
    // The command refuses a number past the snapshot before it reaches the host.
    run(&mut x, "tab 8", &host);
    assert_eq!(x.surfaces.message, None);
    assert_eq!(
        x.shell.as_ref().unwrap().lines().last().unwrap().text,
        "tab: no tab 8 (3 tabs open)"
    );
}

#[test]
fn a_failed_slot_only_retries_on_a_fresh_enter_and_keeps_its_number() {
    let mut x = ui(Harness::new(Kind::Linux).tab);
    let absent = OnceStarter::unavailable();
    let (available, _ports) = stand_in(Kind::Linux, std::io::sink());
    run(&mut x, "open shell://", &desktop(&absent));
    let slot = x.surfaces.tabs.current().unwrap();
    assert!(slot.notice().rows[1].text.contains("Enter"));
    assert!(slot.notice().cursor.is_none());
    assert_eq!(slot.state(), "failed start");
    x.ime_event(Ime::Commit("never to root".into()));
    assert_eq!(x.shell.as_ref().unwrap().input().0, "");
    let mut key = stroke("Enter", "Enter");
    key.repeat = true;
    assert!(!x.program_stroke(0, &key));
    key.repeat = false;
    key.pressed = false;
    assert!(!x.program_stroke(1, &key));
    for _ in 0..3 {
        x.sync_surfaces();
        x.tab_wake(2);
    }
    assert_eq!(absent.calls(), 1);
    key.pressed = true;
    assert!(x.program_stroke(2, &key));
    x.retry_start(&desktop(&absent));
    assert_eq!(absent.calls(), 2);
    x.retry_start(&desktop(&available));
    let slot = x.surfaces.tabs.current().unwrap();
    assert_eq!((slot.id, slot.state()), (2, "running"));
    assert_eq!(x.surfaces.tabs.order.len(), 2);
    assert!(!x.surfaces.tabs.as_ref().unwrap().osc52());
    x.retry_start(&desktop(&available));
    assert_eq!(available.calls(), 1);
}

#[test]
fn refused_addresses_and_untrusted_metadata_open_no_session() {
    let h = Harness::new(Kind::Linux);
    let mut x = ui(h.tab);
    let starter = OnceStarter::unavailable();
    let desktop = desktop(&starter);
    for (line, expected) in [
        ("open xyz://anything", "Unknown session URL scheme"),
        ("open ssh://alice@-example.test", "Invalid session URL"),
        ("tab new shell://?program=anything", "Session URL refused"),
        ("open wsl://Ubuntu", "Session URL refused"),
    ] {
        run(&mut x, line, &desktop);
        assert_eq!(x.surfaces.message.as_deref(), Some(expected));
        assert_eq!(x.surfaces.tabs.order.len(), 1);
    }
    x.select_id(1);
    let tab = x.surfaces.tabs.as_ref().unwrap();
    tab.state.with(|s| {
        s.term
            .advance(b"\x1b]7;wsl://\x07\x1b]7;file:///work\x07\x1b]7;ssh://dev@example.test\x07");
        s.term
            .advance(b"\x1b]8;;ssh://dev@example.test\x07click\x1b]8;;\x07");
        s.term.request_open_link(0, 0);
    });
    x.tab_wake(1);
    assert_eq!(x.surfaces.tabs.current().unwrap().label().url, "shell://");
    x.open_address("https://example.test", false, false, &desktop);
    assert_eq!(x.surfaces.tabs.order.len(), 1);
    assert_eq!(starter.calls(), 0);
    assert!(x.viewer_actions.is_empty());
}

#[test]
fn paste_and_address_gestures_use_the_same_resolver_and_never_reuse_the_viewer() {
    let h = Harness::new(Kind::Linux);
    let mut x = ui(h.tab);
    let absent = OnceStarter::unavailable();
    let host = desktop(&absent);
    x.select_id(ROOT);
    x.keyboard.paste(
        x.shell.as_mut().unwrap(),
        "open https://example.test/?next=wsl://\ntab new https://example.test/?next=wsl://\n",
        0,
    );
    x.dispatch_tabs(true, &host);
    assert_eq!(x.surfaces.active_id(), 3);
    assert_eq!(
        x.viewer_actions,
        vec![ViewerAction::Open("https://example.test/?next=wsl://".into()); 2]
    );
    assert_eq!(x.surfaces.tabs.current().unwrap().state(), "ended");
    x.retry_start(&host);
    assert_eq!(x.viewer_actions.len(), 2);
    run(&mut x, "open file://local file.txt", &host);
    assert!(
        matches!(x.viewer_actions.last(), Some(ViewerAction::Reveal(path)) if path.ends_with("local file.txt"))
    );
    x.select_id(1);
    x.ask_address();
    let mut paste = stroke("KeyV", "v");
    paste.mods = ModifiersState::CONTROL;
    let enter = stroke("Enter", "Enter");
    x.clipboard.writes = Some(vec!["shell://\nopen wsl://".into()]);
    assert_eq!(x.route_stroke(&paste, false, false), TabKey::Address);
    x.address_key(&paste, &host);
    x.address_key(&enter, &host);
    assert!(
        x.surfaces
            .address
            .as_ref()
            .unwrap()
            .prompt(60)
            .contains("refused")
    );
    x.clipboard.writes = Some(vec!["https://example.test".into()]);
    x.address_key(&paste, &host);
    assert_eq!(x.viewer_actions.len(), 3);
    x.address_key(&enter, &host);
    assert_eq!(x.surfaces.active_id(), 5);
    assert_eq!(
        x.viewer_actions.last(),
        Some(&ViewerAction::Open("https://example.test/".into()))
    );
    x.ask_address();
    x.ime_event(Ime::Commit("something://long-string".into()));
    let prompt = x.surfaces.address.as_ref().unwrap().prompt(12);
    assert!(prompt.chars().take(12).any(|c| c == '|'));
    x.address_key(&enter, &host);
    assert_eq!(
        x.surfaces.message.as_deref(),
        Some("Unknown session URL scheme")
    );
    assert_eq!(x.surfaces.active_id(), 5);
    assert_eq!(absent.calls(), 0);
    assert!(h.writes.try_recv().is_err());
}

#[test]
fn switching_saves_find_selection_and_anchor_but_invalidates_old_targets() {
    use crate::tab::scroll::Motion;
    use xiu_term::select::{Point, SelKind};
    let h = Harness::new(Kind::Linux);
    let mut x = ui(h.tab);
    let (starter, _ports) = stand_in(Kind::Linux, std::io::sink());
    let state = x.surfaces.tabs.as_ref().unwrap().state.clone();
    state.with(|s| {
        s.term.advance("entry\r\n".repeat(28).as_bytes());
        s.term.select_start(
            Point {
                line: s.term.line_of(0, 0),
                col: 0,
            },
            SelKind::Chars,
        );
        s.term.select_extend(Point {
            line: s.term.line_of(0, 0),
            col: 3,
        });
        x.presented_tab = Some(PresentedTab::new(1, &s.term, &TermExtras::default()));
    });
    x.open_find();
    x.find_ime(&Ime::Commit("entry".into()));
    x.surfaces.tabs.as_mut().unwrap().scroll(Motion::Top);
    let anchor = state.with(|s| s.scroll.anchor.unwrap());
    x.terminal_menu(0, (20., 20.), Some("https://stale.test/".into()));
    x.motion.hover = Some("old".into());
    x.open_address("shell://", false, true, &desktop(&starter));
    assert!(x.menu_link.is_none() && x.motion.hover.is_none() && x.surfaces.menu.is_none());
    assert!(x.surfaces.find.is_none() && x.presented_tab.is_none());
    x.surfaces.tabs.as_ref().unwrap().state.with(|s| {
        assert!(s.term.selection().is_none());
        assert!(s.scroll.anchor.is_none());
    });
    x.open_find();
    x.find_ime(&Ime::Commit("second".into()));
    x.select_id(1);
    assert!(x.surfaces.find.as_ref().unwrap().bar().contains("entry"));
    state.with(|s| {
        assert!(s.term.selection().is_some());
        assert_eq!(s.scroll.anchor, Some(anchor));
    });
    x.select_id(2);
    assert!(x.surfaces.find.as_ref().unwrap().bar().contains("second"));
    x.terminal_choice(1, menu::Action::OpenLink);
    assert!(x.viewer_actions.is_empty());
}

#[test]
fn a_new_child_takes_keyboard_ownership_from_the_settings_page() {
    let h = Harness::new(Kind::Linux);
    let mut x = ui(h.tab);
    x.select_id(ROOT);
    x.keyboard.menu();
    assert!(x.keyboard.page.active());
    x.select_id(1);
    assert!(!x.keyboard.page.active());
    let mut a = stroke("KeyA", "a");
    a.text = Some("a".into());
    assert_eq!(x.route_stroke(&a, false, false), TabKey::Program);
    x.program_stroke(1, &a);
    assert_eq!(recv(&h.writes), b"a");
}

#[test]
fn chords_cycle_both_ways_and_target_numbers_even_from_root() {
    let mut x = ui(Harness::new(Kind::Linux).tab);
    let host = OnceStarter::unavailable();
    for _ in 0..8 {
        x.open_address("shell://", false, true, &desktop(&host));
    }
    let ctrl = ModifiersState::CONTROL;
    for (mods, id) in [
        (ctrl, 0),
        (ctrl | ModifiersState::SHIFT, 9),
        (ctrl | ModifiersState::SHIFT, 8),
    ] {
        let mut key = stroke("Tab", "Tab");
        key.mods = mods;
        assert_eq!(x.route_stroke(&key, false, false), TabKey::Switch);
        x.cycle(key.mods.shift_key(), true);
        assert_eq!(x.surfaces.active_id(), id);
    }
    x.select_id(ROOT);
    for n in 1..=9 {
        let mut key = stroke(&format!("Digit{n}"), &n.to_string());
        key.mods = ctrl;
        assert_eq!(x.route_stroke(&key, false, false), TabKey::Select(n));
        x.tab_request(Select(n), true, &desktop(&host));
        assert_eq!(x.surfaces.active_id(), n as u64);
        key.repeat = true;
        assert_eq!(x.route_stroke(&key, false, false), TabKey::Consumed);
    }
    let mut key = stroke("KeyT", "T");
    key.mods = ctrl | ModifiersState::SHIFT;
    assert_eq!(x.route_stroke(&key, false, false), TabKey::NewTab);
    x.ask_address();
    x.address_key(&stroke("Escape", "Escape"), &desktop(&host));
    assert!(x.surfaces.address.is_none());
    for _ in 9..=LIMIT {
        x.open_address("shell://", false, true, &desktop(&host));
    }
    assert_eq!(x.surfaces.tabs.order.len(), LIMIT);
    assert_eq!(host.calls(), LIMIT - 1);
    assert!(x.surfaces.message.as_ref().unwrap().contains("64"));
}

#[test]
fn strip_release_requires_the_same_id_and_middle_close_asks_its_owner() {
    let h = Harness::new(Kind::Linux);
    *h.running.lock().unwrap() = None;
    let mut x = ui(h.tab);
    let host = OnceStarter::unavailable();
    x.open_address("shell://", false, true, &desktop(&host));
    let left = MouseButton::Left;
    let middle = MouseButton::Middle;
    let button = |x: &mut Xiu<()>, state, b, id| {
        assert!(x.bar_button(state, b, Bar::hit(b, Some(id), false), &desktop(&host)));
    };
    button(&mut x, Pressed, left, 1);
    button(&mut x, Released, left, 0);
    assert_eq!(x.surfaces.active_id(), 2);
    button(&mut x, Pressed, left, 0);
    button(&mut x, Released, left, 0);
    assert_eq!(x.surfaces.active_id(), 0);
    button(&mut x, Pressed, middle, 0);
    button(&mut x, Released, middle, 0);
    assert_eq!(x.surfaces.tabs.order.len(), 2);
    button(&mut x, Pressed, middle, 1);
    button(&mut x, Released, middle, 1);
    assert_eq!(x.surfaces.active_id(), 1);
    assert_eq!(x.surfaces.owner(), Some(Owner::Tab));
    x.answer_widget(1, MenuOutcome::Activate(menu::Action::Cancel));
    run(&mut x, "tab close 2", &desktop(&host));
    assert_eq!(x.surfaces.tabs.order.len(), 1);
    run(&mut x, "tab close", &desktop(&host));
    assert_eq!(x.surfaces.owner(), Some(Owner::Tab));
    assert!(h.closed.try_recv().is_err());
    x.answer_widget(2, MenuOutcome::Activate(menu::Action::Cancel));
    let hit = Bar::hit(left, None, true);
    x.bar_button(Pressed, left, hit, &desktop(&host));
    x.bar_button(Released, left, hit, &desktop(&host));
    assert!(x.surfaces.address.is_some());
}

#[test]
fn hidden_deadlines_resize_all_and_late_close_does_not_remove_the_front() {
    let first = Harness::new(Kind::Linux);
    let mut x = ui(first.tab);
    x.select_id(ROOT);
    let second = Harness::numbered(x.surfaces.tabs.push("shell://", "Shell"), Kind::Linux);
    x.surfaces.attach(second.tab);
    x.select_id(2);
    second.output.send(b"\x1b]2;second\x07".to_vec()).unwrap();
    assert!(matches!(
        recv(&second.wakes),
        UserEvent::PtyOutput { tab: 2 }
    ));
    x.tab_wake(2);
    assert_eq!(x.surfaces.tabs.current().unwrap().title(), "second");
    x.resize_tab(Some(Size::cells(63, 20).into()));
    let mut deadline = None;
    x.poll_tabs(0, &mut false, &mut deadline);
    assert!(deadline.is_some());
    x.poll_tabs(deadline.unwrap(), &mut false, &mut None);
    assert_eq!(recv(&first.sizes), Size::cells(63, 20));
    assert_eq!(recv(&second.sizes), Size::cells(63, 20));
    x.close_child(1);
    recv(&first.closed);
    assert_eq!(x.surfaces.active_id(), 2);
    let closed = x.poll_tabs(6000, &mut false, &mut None).unwrap();
    assert_eq!(closed, (1, CloseTarget::Tab));
    x.retire(closed.0);
    assert_eq!(x.surfaces.active_id(), 2);
    assert!(x.tab_wake(1).is_none());
    assert!(second.closed.try_recv().is_err());
    *second.running.lock().unwrap() = None;
    assert!(!x.request_next_close(CloseTarget::Window));
    assert_eq!(x.surfaces.widget().unwrap().title_lines[0], "Tab 1");
    assert_eq!(x.surfaces.active_id(), 2);
}

#[test]
fn window_close_sequences_children_and_cancel_preserves_the_pending_one() {
    let first = Harness::new(Kind::Linux);
    *first.running.lock().unwrap() = None;
    let mut x = ui(first.tab);
    let (second, _ports) = stand_in(Kind::Linux, std::io::sink());
    x.open_address("shell://", false, true, &desktop(&second));
    assert!(!x.request_next_close(CloseTarget::Window));
    assert_eq!(
        x.poll_tabs(6000, &mut false, &mut None),
        Some((2, CloseTarget::Window))
    );
    x.retire(2);
    assert!(!x.request_next_close(CloseTarget::Window));
    assert_eq!(x.surfaces.owner(), Some(Owner::Window));
    x.answer_widget(6001, MenuOutcome::Activate(menu::Action::Cancel));
    assert!(!x.window_closing());
    assert!(first.closed.try_recv().is_err());
    *first.running.lock().unwrap() = Some(Vec::new());
    assert!(!x.request_next_close(CloseTarget::Window));
    recv(&first.closed);
    assert_eq!(
        x.poll_tabs(12000, &mut false, &mut None),
        Some((1, CloseTarget::Window))
    );
    x.retire(1);
    assert!(x.request_next_close(CloseTarget::Window));
    assert_eq!(x.surfaces.active_id(), 0);
}

/// A new window on the account's kept profiles, up to where its first tab may open.
fn next_window(folder: &xiu_core::profile_store::MemoryFolder) -> Xiu<()> {
    let mut x = crate::window::tests::empty_ui(WakeSender::new((), |_, _| true));
    x.profiles = ProfileStore::new(folder.clone());
    x.restore_profiles();
    x
}

fn root_text(x: &mut Xiu<()>) -> String {
    let shell = x.shell.as_ref().unwrap();
    let rows = x.keyboard.view(shell, 0).rows;
    rows.into_iter().map(|r| r.text).collect()
}

fn type_in_root(x: &mut Xiu<()>, lines: &[&str]) {
    for line in lines {
        let shell = x.shell.as_mut().unwrap();
        commands::key(&mut x.keyboard, shell, Key::Text((*line).into()), 0);
        commands::key(&mut x.keyboard, shell, Key::Enter, 1);
    }
    x.sync_surfaces();
}

#[test]
fn a_closed_window_s_profiles_and_layout_open_the_next_one() {
    use xiu_core::profile_store::MemoryFolder;
    use xiu_term::layout::Layout;
    let folder = MemoryFolder::default();
    let mut x = next_window(&folder);
    x.surfaces.attempted = true;
    type_in_root(
        &mut x,
        &[
            "profile new tools wsl://",
            "profile set tools font Test Mono",
            "profile set tools size 21",
            "profile set tools layout french",
            "profile set default size 13",
            "profile set default startup tools,default",
            "keymap set german",
        ],
    );
    assert_eq!(folder.saves(), 1, "one save for one event");
    x.sync_surfaces();
    assert_eq!(folder.saves(), 1);
    // A tab's zoom is the tab's own.
    let (a, _a) = stand_in(Kind::Linux, std::io::sink());
    x.open_profile("default", true, &desktop(&a));
    x.surfaces.zoom(FontKey::Larger);
    x.sync_surfaces();
    assert_eq!(x.surfaces.console().unwrap().size, 14);
    assert_eq!(folder.saves(), 1);
    drop(x);

    let mut x = next_window(&folder);
    x.surfaces.tabs.fonts.insert("test mono".into());
    let shells = [(), ()].map(|_| stand_in(Kind::Linux, std::io::sink()));
    let shell = Turns::new(shells.map(|(starter, _)| starter));
    let (wsl, _c) = stand_in(Kind::Conpty, std::io::sink());
    x.startup(&Launchers {
        wsl: &wsl,
        ..desktop(&shell)
    });
    // One shell is the console's.
    assert_eq!((shell.calls(), wsl.calls()), (2, 1));
    assert_eq!(x.surfaces.message, None);
    let tabs: Vec<_> = x
        .surfaces
        .tabs
        .order
        .iter()
        .map(|s| (s.title(), s.console.font.as_deref(), s.console.size))
        .collect();
    assert_eq!(
        tabs,
        [("tools", Some("Test Mono"), 21), ("default", None, 13)]
    );
    assert_eq!(x.key_state(0).0, Layout::French);
    x.select_id(ROOT);
    assert_eq!(x.key_state(1).0, Layout::German, "Root has its own layout");
    x.sync_surfaces();
    assert_eq!(folder.saves(), 1, "restoring is no change");
}

#[test]
fn a_layout_allowed_in_a_plain_tab_is_kept_once_root_has_it() {
    use xiu_core::profile_store::MemoryFolder;
    use xiu_term::layout::Layout;
    let folder = MemoryFolder::default();
    let mut x = next_window(&folder);
    let (a, _a) = stand_in(Kind::Linux, std::io::sink());
    x.open_address("shell://", false, true, &desktop(&a));
    x.sync_surfaces();
    let tab = x.surfaces.tabs.as_ref().unwrap();
    tab.state.with(|s| s.term.keyboard_restore(Layout::Dvorak));
    x.select_id(ROOT);
    x.sync_surfaces();
    assert_eq!(next_window(&folder).keyboard.saved(), Layout::Dvorak);
}

#[test]
fn a_broken_profiles_file_is_told_once_beside_the_built_in_tab() {
    use xiu_core::profile_store::MemoryFolder;
    let folder = MemoryFolder::default();
    folder.set_file(Some(b"liminal-xiu profiles 1\nlayout = german\n[prof"));
    let before = folder.file();
    let mut x = next_window(&folder);
    let (a, _a) = stand_in(Kind::Linux, std::io::sink());
    x.startup(&desktop(&a));
    assert_eq!(x.surfaces.tabs.current().unwrap().title(), "default");
    assert!(x.surfaces.message.as_ref().unwrap().contains("Root"));
    x.select_id(ROOT);
    assert_eq!(root_text(&mut x).matches("is incomplete").count(), 1);
    type_in_root(&mut x, &["profile set default size 20"]);
    assert!(!root_text(&mut x).contains("is incomplete"));
    assert_eq!(folder.file(), before);
    x.select_id(CONSOLE);
    assert_eq!(x.surfaces.console().unwrap().size, 20, "for this window");
}

#[test]
fn a_full_disk_is_told_in_the_window_and_the_next_change_saves_everything() {
    use xiu_core::profile_store::{MemoryFolder, Step};
    let folder = MemoryFolder::default();
    let mut x = next_window(&folder);
    let (a, _a) = stand_in(Kind::Linux, std::io::sink());
    x.open_profile("default", true, &desktop(&a));
    folder.fail(Some((Step::Write, std::io::ErrorKind::StorageFull)));
    let edit = |x: &mut Xiu<()>, field: &str, value: &str| {
        let args = ["set", "default", field, value].map(String::from);
        x.shell.as_mut().unwrap().profile_command(&args).unwrap();
        x.sync_surfaces();
    };
    edit(&mut x, "size", "20");
    assert!(x.surfaces.message.as_ref().unwrap().contains("See Root"));
    assert_eq!(x.surfaces.console().unwrap().size, 20);
    assert_eq!(folder.file(), None);
    x.select_id(ROOT);
    assert!(root_text(&mut x).contains("Could not save the profiles"));
    folder.fail(None);
    edit(&mut x, "padding", "9");
    assert_eq!(x.surfaces.message, None);
    let next = next_window(&folder);
    let kept = next.shell.as_ref().unwrap().profiles();
    let console = kept.get("default").unwrap().console();
    assert_eq!((console.size, console.style.padding), (20, 9));
}

#[test]
fn two_windows_share_their_edits_and_open_tabs_follow() {
    use xiu_core::profile_store::MemoryFolder;
    let folder = MemoryFolder::default();
    let mut x = next_window(&folder);
    let mut other = next_window(&folder);
    let (a, _a) = stand_in(Kind::Linux, std::io::sink());
    other.open_profile("default", true, &desktop(&a));
    other.surfaces.zoom(FontKey::Larger);
    type_in_root(&mut x, &["profile set default padding 11"]);
    other.select_id(ROOT);
    type_in_root(&mut other, &["profile set default bell off"]);
    other.select_id(1);
    let console = other.surfaces.console().unwrap();
    assert_eq!((console.size, console.style.padding), (17, 11));
    // The first window edits what it has not seen changed.
    type_in_root(&mut other, &["profile set default size 30"]);
    type_in_root(&mut x, &["profile set default size 40"]);
    assert!(root_text(&mut x).contains("Not applied from here: default size"));
    let kept = x.shell.as_ref().unwrap().profiles().get("default").unwrap();
    assert_eq!((kept.size, kept.bell), (Some(30), false));
}

#[test]
fn a_restored_layout_is_no_choice_against_another_window_s() {
    use xiu_core::profile_store::MemoryFolder;
    use xiu_term::layout::Layout;
    let folder = MemoryFolder::default();
    type_in_root(&mut next_window(&folder), &["keymap set german"]);
    let mut x = next_window(&folder);
    type_in_root(&mut next_window(&folder), &["keymap set french"]);
    type_in_root(&mut x, &["profile set default size 20"]);
    assert_eq!(x.surfaces.message, None);
    assert_eq!(x.keyboard.saved(), Layout::German, "its own until closed");
    assert_eq!(next_window(&folder).keyboard.saved(), Layout::French);
}

#[test]
fn a_paste_question_sends_nothing_after_switch_end_replace_or_reconnect() {
    use menu::{Action, MenuOutcome};
    use xiu_pty::Ended;
    let first = Harness::new(Kind::Linux);
    let mut x = ui(first.tab);
    x.clipboard.writes = Some(vec!["secret\nline".into()]);
    x.paste_in_tab(0, "secret\nline");
    assert!(x.surfaces.widget().is_some());
    let (second, _ports) = stand_in(Kind::Linux, std::io::sink());
    x.open_address("shell://", false, true, &desktop(&second));
    x.answer_widget(1, MenuOutcome::Activate(Action::Paste));
    assert!(first.writes.try_recv().is_err());
    x.select_id(1);
    x.answer_widget(2, MenuOutcome::Activate(Action::Paste));
    assert!(first.writes.try_recv().is_err());
    assert!(x.surfaces.widget().is_none());

    // The same for a tab that was open already.
    x.paste_in_tab(2, "there\nand back");
    assert!(x.surfaces.widget().is_some());
    x.select_id(2);
    x.answer_widget(2, MenuOutcome::Activate(Action::Paste));
    x.select_id(1);
    assert!(x.surfaces.widget().is_none());
    x.answer_widget(2, MenuOutcome::Activate(Action::Paste));
    assert!(first.writes.try_recv().is_err());

    x.paste_in_tab(3, "again\nline");
    first.exit.send(Ended::Exit(0)).unwrap();
    recv(&first.wakes);
    x.tab_wake(1);
    x.answer_widget(4, MenuOutcome::Activate(Action::Paste));
    assert!(first.writes.try_recv().is_err());
    let (again, _again_ports) = stand_in(Kind::Linux, std::io::sink());
    x.select_id(1);
    x.retry_start(&desktop(&again));
    x.answer_widget(5, MenuOutcome::Activate(Action::Paste));
    assert!(first.writes.try_recv().is_err());
}

#[test]
fn approving_a_paste_sends_the_shown_text_not_a_later_clipboard() {
    use menu::{Action, MenuOutcome};
    let h = Harness::new(Kind::Linux);
    let mut x = ui(h.tab);
    x.clipboard.writes = Some(vec!["shown\ntext".into()]);
    x.paste_in_tab(0, "shown\ntext");
    x.clipboard.writes = Some(vec!["other\nclipboard".into()]);
    x.answer_widget(1, MenuOutcome::Activate(Action::Paste));
    assert_eq!(recv(&h.writes), b"shown\rtext");
    assert!(h.writes.try_recv().is_err());
}

#[test]
fn a_clipboard_that_refuses_is_retried_once_then_told_once() {
    use menu::{Action, MenuOutcome};
    let h = Harness::new(Kind::Linux);
    let mut x = ui(h.tab);
    x.clipboard.writes = Some(vec!["once".into()]);
    x.clipboard.read_failures = 1;
    x.paste_clipboard(0);
    assert_eq!(x.clipboard.read_attempts, 2);
    assert_eq!(recv(&h.writes), b"once");
    assert!(x.surfaces.tabs.as_ref().unwrap().status().is_none());

    x.paste_in_tab(1, "held\nlines");
    x.clipboard.read_failures = 2;
    x.paste_clipboard(2);
    assert_eq!(x.clipboard.read_attempts, 4);
    assert!(h.writes.try_recv().is_err());
    let status = x
        .surfaces
        .tabs
        .as_ref()
        .unwrap()
        .status()
        .map(str::to_owned);
    assert!(status.is_some_and(|s| s.contains("Paste failed")));
    x.answer_widget(3, MenuOutcome::Activate(Action::Paste));
    assert_eq!(recv(&h.writes), b"held\rlines");
}

#[cfg(feature = "page")]
#[test]
fn a_saved_profile_name_wins_over_a_page_path() {
    let mut x = with_profiles(&["new notes.html"]);
    for (typed, saved) in [("notes.html", true), ("other.html", false)] {
        let (starter, _child) = stand_in(Kind::Conpty, std::io::sink());
        x.select_id(ROOT);
        x.ask_address();
        x.address_ime(&Ime::Commit(typed.into()));
        x.address_key(&stroke("Enter", "Enter"), &desktop(&starter));
        assert_eq!(starter.calls(), usize::from(saved), "{typed}");
        assert_eq!(x.surfaces.widget().is_some(), !saved, "{typed}");
        assert_eq!(x.surfaces.tabs.order.len(), 1);
    }
}

fn found(x: &mut Xiu<()>, program: Option<&str>) -> (String, xiu_render::Place) {
    let slot = x.surfaces.tabs.current_mut().unwrap();
    slot.set_program(program);
    let label = slot.label();
    assert_eq!((label.title, label.place), (slot.name(), slot.place()));
    (label.title.to_string(), label.place)
}

#[test]
fn a_tab_is_named_by_the_program_in_it_and_a_given_name_wins() {
    use xiu_render::Place::{Here, Remote, RemoteNamed};
    let mut x = ui(Harness::new(Kind::Linux).tab);
    // Before the first look, and whenever none can tell: the shell that the tab started.
    assert_eq!(found(&mut x, None), ("shell".into(), Here));
    assert_eq!(found(&mut x, Some("vim")), ("vim".into(), Here));
    // A program that goes to another computer: the name says it, and the tab has the colour of such a tab.
    for far in ["ssh", "mosh-client", "SSH.EXE"] {
        assert_eq!(found(&mut x, Some(far)), (far.into(), Remote));
    }
    // It ends: the shell again, on this computer.
    assert_eq!(found(&mut x, Some("bash")), ("bash".into(), Here));
    assert_eq!(found(&mut x, None), ("shell".into(), Here));
    // A title that the program sets is the window's and the document's, not the row's.
    x.surfaces.tabs.as_mut().unwrap().title = "reader@example: ~/src".into();
    assert_eq!(found(&mut x, Some("bash")), ("bash".into(), Here));
    assert_eq!(
        x.surfaces.tabs.current().unwrap().title(),
        "reader@example: ~/src"
    );
    // What the look needs to find the program: the process that the tab started.
    let slot = x.surfaces.tabs.current().unwrap();
    let pid = slot.pty.as_ref().unwrap().session.pid();
    let watch = slot.watch().unwrap();
    assert_eq!((watch.id, watch.pid), (slot.id, pid));
    assert!(watch.session.upgrade().is_some());
    // A name from a command wins over the program, and a name that the person typed over both. The name does not
    // say where the tab is, so the word does.
    x.surfaces
        .tabs
        .current_mut()
        .unwrap()
        .set_title("demo".into());
    assert_eq!(found(&mut x, Some("vim")), ("demo".into(), Here));
    assert_eq!(found(&mut x, Some("ssh")), ("demo".into(), RemoteNamed));
    x.surfaces.tabs.current_mut().unwrap().rename = Some("build".into());
    assert_eq!(found(&mut x, Some("ssh")), ("build".into(), RemoteNamed));
    assert_eq!(found(&mut x, Some("vim")), ("build".into(), Here));
    x.surfaces.tabs.current_mut().unwrap().rename = None;
    x.surfaces.tabs.current_mut().unwrap().command_title = None;
    // The program of a tab that has ended is not in it any more.
    let h = Harness::new(Kind::Linux);
    let mut x = ui(h.tab);
    assert_eq!(found(&mut x, Some("ssh")), ("ssh".into(), Remote));
    h.output.send(Vec::new()).unwrap();
    h.exit.send(xiu_pty::Ended::Exit(0)).unwrap();
    while !x.surfaces.tabs.as_ref().unwrap().ended() {
        recv(&h.wakes);
        x.tab_wake(1);
    }
    assert_eq!(found(&mut x, Some("ssh")), ("shell".into(), Here));
    assert!(x.surfaces.tabs.current().unwrap().watch().is_none());
}

#[test]
fn an_ssh_tab_is_on_another_computer_and_wsl_is_this_one() {
    use xiu_render::Place::{Here, Remote, RemoteNamed};
    let block = |x: &Xiu<()>| {
        let blocks = x.surfaces.row_blocks();
        let row::Show::Text(name) = &blocks[0].items[0].show else {
            panic!("the host is a text");
        };
        (name.clone(), blocks[0].ground)
    };
    let here = row::Item {
        show: row::Show::Text("here".into()),
        ink: xiu_render::Ink::Bright,
        bold: true,
        rank: 5,
    };
    let host = row::Facts {
        blocks: vec![row::Block {
            plugin: "host",
            ground: xiu_render::Ground::Tag,
            items: vec![here],
            hint: String::new(),
        }],
        programs: Vec::new(),
    };
    // An SSH tab is named by its address, whatever a look says, and Xiu does not look into it.
    let mut x = empty_ui(WakeSender::new((), |_, _| true));
    x.surfaces.front = Front::Tab;
    let id = x
        .surfaces
        .tabs
        .push("ssh://reader@build.example.test:2222", "SSH");
    x.surfaces.attach(Harness::ssh(Kind::Linux).tab);
    assert_eq!(id, 1);
    assert_eq!(
        found(&mut x, None),
        ("reader@build.example.test".into(), Remote)
    );
    assert_eq!(
        found(&mut x, Some("vim")),
        ("reader@build.example.test".into(), Remote)
    );
    let slot = x.surfaces.tabs.current().unwrap();
    assert_eq!(slot.remote_host(), Some("build.example.test"));
    assert!(slot.watch().is_none());
    // While it is selected, the host's block names the other computer, on the ground of such a tab.
    x.surfaces.row.give(host.clone());
    assert_eq!(block(&x), ("build".into(), xiu_render::Ground::Remote));
    // The looks are told the same, so that they know what the row shows.
    let hits = xiu_render::TabHits::default();
    x.surfaces.sync_row(&hits, true);
    let told = x.surfaces.row.told().remote;
    assert_eq!(told.as_deref(), Some("build.example.test"));
    x.surfaces.front = Front::Root;
    assert_eq!(block(&x), ("here".into(), xiu_render::Ground::Tag));
    x.surfaces.sync_row(&hits, true);
    assert_eq!(x.surfaces.row.told().remote, None);
    x.surfaces.front = Front::Tab;
    x.surfaces.tabs.current_mut().unwrap().rename = Some("build box".into());
    assert_eq!(found(&mut x, None), ("build box".into(), RemoteNamed));
    assert_eq!(block(&x).0, "build");

    // An ordinary tab in which ssh runs is coloured, but where it goes is not known: the host's block stays.
    let mut x = ui(Harness::new(Kind::Linux).tab);
    x.surfaces.row.give(host.clone());
    assert_eq!(found(&mut x, Some("ssh")), ("ssh".into(), Remote));
    assert_eq!(x.surfaces.tabs.current().unwrap().remote_host(), None);
    assert_eq!(block(&x).0, "here");

    // WSL is this computer: named by its profile, never coloured, and not looked into.
    let mut x = empty_ui(WakeSender::new((), |_, _| true));
    x.surfaces.front = Front::Tab;
    x.surfaces.tabs.push("wsl://", "WSL");
    x.surfaces.attach(Harness::new(Kind::Conpty).tab);
    x.surfaces.row.give(host);
    assert_eq!(found(&mut x, None), ("wsl".into(), Here));
    assert_eq!(found(&mut x, Some("ssh")), ("wsl".into(), Here));
    assert!(x.surfaces.tabs.current().unwrap().watch().is_none());
    assert_eq!(block(&x).0, "here");
    x.surfaces.tabs.current_mut().unwrap().profile = Some(Profile {
        name: "Ubuntu".into(),
        ..Profile::default()
    });
    assert_eq!(found(&mut x, None), ("Ubuntu".into(), Here));
}

#[test]
fn the_looks_are_told_the_tabs_of_the_row_and_their_programs_are_taken() {
    let h = [1, 2].map(|id| Harness::numbered(id, Kind::Linux));
    let [a, b] = h.map(|h| h.tab);
    let mut x = ui(a);
    assert_eq!(x.surfaces.tabs.push("shell://", "Shell"), 2);
    x.surfaces.attach(b);
    let cell = xiu_core::grid::CellSize {
        width: 10,
        height: 21,
    };
    let programs = |list: &[(u64, Option<&str>)]| row::Facts {
        blocks: Vec::new(),
        programs: list
            .iter()
            .map(|(id, name)| (*id, name.map(String::from)))
            .collect(),
    };
    let names = |x: &Xiu<()>| -> Vec<String> {
        let slots = x.surfaces.tabs.order.iter();
        slots.map(|slot| slot.name().to_string()).collect()
    };
    let hits = |x: &Xiu<()>, width: u32| {
        let labels: Vec<_> = x.surfaces.tabs.order.iter().map(|s| s.label()).collect();
        let bars = xiu_render::TabBars {
            tabs: &labels,
            active: 2,
            address: x.surfaces.address.as_ref().map(|_| "URL"),
            ..Default::default()
        };
        let at = controls::RowAt::Bottom;
        xiu_render::TabHits::new((width, 100), cell, 1., at, bars)
    };
    // Both tabs stand in the row: both are looked at, and what was found is their name.
    let both = programs(&[(1, Some("vim")), (2, Some("htop"))]);
    x.surfaces.row.give(both);
    let wide = hits(&x, 1200);
    x.surfaces.sync_row(&wide, true);
    assert_eq!(names(&x), ["vim", "htop"]);
    let told = x.surfaces.row.told();
    assert_eq!(told.tabs.iter().map(|t| t.id).collect::<Vec<_>>(), [1, 2]);
    assert!(told.seen);
    // The looks are told the cells that the tabs leave: 120, less the four of λ, thirteen for each tab and three
    // for the button.
    assert_eq!((wide.spare(), told.room), (Some(87), Some(87)));
    assert_eq!(told.remote, None);
    // The line of an address stands over the row and is gone in a moment: the looks go on.
    x.ask_address();
    let covered = hits(&x, 1200);
    assert!(covered.button(1).is_none());
    x.surfaces.sync_row(&covered, true);
    assert_eq!(x.surfaces.row.told().tabs.len(), 2);
    x.surfaces.address = None;
    // A row with room for the selected tab alone: only that one is looked at. The other keeps what was found,
    // and the right side has no room.
    let narrow = hits(&x, 90);
    assert!(narrow.button(1).is_none() && narrow.button(2).is_some());
    x.surfaces.row.give(programs(&[(2, Some("bash"))]));
    x.surfaces.sync_row(&narrow, true);
    assert_eq!(names(&x), ["vim", "bash"]);
    let told = x.surfaces.row.told();
    assert_eq!((told.tabs.len(), told.room), (1, None));
    // The other tab is back in the row before a look at it: it still has its name, and so has one that the last
    // look did not reach.
    x.surfaces.sync_row(&wide, true);
    assert_eq!(names(&x), ["vim", "bash"]);
    x.surfaces.row.give(programs(&[(1, Some("less"))]));
    x.surfaces.sync_row(&wide, true);
    assert_eq!(names(&x), ["less", "bash"]);
    // A tab that was looked at, and of which nothing could be told, is its shell again.
    x.surfaces
        .row
        .give(programs(&[(1, Some("vim")), (2, None)]));
    x.surfaces.sync_row(&wide, true);
    assert_eq!(names(&x), ["vim", "shell"]);
    // Without the row on the screen nothing is looked at.
    x.surfaces.sync_row(&xiu_render::TabHits::default(), false);
    let told = x.surfaces.row.told();
    assert!(told.tabs.is_empty() && !told.seen);
    assert_eq!(names(&x), ["vim", "shell"]);
}

#[test]
fn the_rows_setting_is_changed_by_a_command_and_kept_with_the_windows_settings() {
    let mut x = ui(Harness::new(Kind::Linux).tab);
    let enter = |x: &mut Xiu<()>, line: &str| {
        let shell = x.shell.as_mut().unwrap();
        commands::key(&mut x.keyboard, shell, Key::Text(line.into()), 0);
        commands::key(&mut x.keyboard, shell, Key::Enter, 1);
        x.sync_console();
    };
    let said = |x: &Xiu<()>| {
        x.shell
            .as_ref()
            .unwrap()
            .lines()
            .last()
            .unwrap()
            .text
            .clone()
    };
    let start = |x: &mut Xiu<()>| {
        let kept = x.store.load_row().unwrap();
        let shell = x.shell.as_mut().unwrap();
        shell.set_row(&row::names(), &row::COLOURS.map(|c| c.0), kept.as_deref());
        x.sync_console();
    };
    let is = |x: &Xiu<()>| (x.surfaces.row.plugins().join(" "), x.surfaces.row.look());
    use xiu_render::RowLook::{Classic, Vivid};
    // As Xiu comes: all five in their order, in the first set of colours, and nothing is written for that.
    start(&mut x);
    assert_eq!(is(&x), ("load gpu date time host".into(), Classic));
    assert_eq!(x.store.load_row().unwrap(), None);
    enter(&mut x, "row");
    assert_eq!(
        said(&x),
        "row: load gpu date time host (at: bottom, colours: classic)"
    );
    assert_eq!(x.store.load_row().unwrap(), None);
    enter(&mut x, "row set time host");
    assert_eq!(is(&x), ("time host".into(), Classic));
    assert_eq!(
        x.store.load_row().unwrap().as_deref(),
        Some("classic time host")
    );
    enter(&mut x, "row colours vivid");
    assert_eq!(is(&x), ("time host".into(), Vivid));
    assert_eq!(
        x.store.load_row().unwrap().as_deref(),
        Some("vivid time host")
    );
    // A name that no plug-in has is refused with the names there are, and nothing changes.
    enter(&mut x, "row set time weather");
    assert_eq!(
        said(&x),
        "row: no plug-in called weather (there are: load, gpu, date, time, host)"
    );
    enter(&mut x, "row colours neon");
    assert_eq!(
        said(&x),
        "row: no colours called neon (there are: classic, vivid)"
    );
    assert_eq!(is(&x), ("time host".into(), Vivid));
    assert_eq!(
        x.store.load_row().unwrap().as_deref(),
        Some("vivid time host")
    );
    // The next window starts with what was kept.
    x.surfaces.row = row::Row::default();
    start(&mut x);
    assert_eq!(is(&x), ("time host".into(), Vivid));
    // Nothing at the right is a setting too.
    enter(&mut x, "row set none");
    assert_eq!(said(&x), "row: none (at: bottom, colours: vivid)");
    assert_eq!(is(&x), (String::new(), Vivid));
    assert_eq!(x.store.load_row().unwrap().as_deref(), Some("vivid"));
    x.surfaces.row = row::Row::default();
    start(&mut x);
    assert_eq!(is(&x), (String::new(), Vivid));
    // What was kept by a Xiu with other plug-ins is not taken in part.
    x.store.save_row("vivid time weather").unwrap();
    start(&mut x);
    assert_eq!(is(&x), ("load gpu date time host".into(), Classic));
    // A row that somebody chose before there was a `gpu` stays as it is, also when it was all that there was.
    x.store.save_row("classic load date time host").unwrap();
    start(&mut x);
    assert_eq!(is(&x), ("load date time host".into(), Classic));
    // Its place is kept beside that, by itself.
    use controls::RowAt::Top;
    let before = x.store.load_row().unwrap();
    assert_eq!(x.store.load_tabs().unwrap(), None);
    enter(&mut x, "row at top");
    assert_eq!(x.store.load_tabs().unwrap(), Some(Top));
    enter(&mut x, "row at middle");
    assert_eq!(x.store.load_tabs().unwrap(), Some(Top));
    assert_eq!(x.store.load_row().unwrap(), before);
}
