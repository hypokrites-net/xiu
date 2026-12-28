use super::draw::{LETTERS, PICTURES, PLATE, colours, letters};
use super::kinds::{Kind as KindRow, Part};
use super::*;
use crate::page::own::Writer;
use crate::page::page_set::pictures;
use crate::page::tests::Folder;
use crate::tab::tests::{Harness, OnceStarter, stand_in};
use crate::window::access::surface_tests::{show, tree};
use crate::window::access::tree::Action as Spoken;
use crate::window::address::Bar;
use crate::window::tests::{empty_ui, stroke};
use tabs::Launchers;
use winit::event::{DeviceId, ElementState};
use xiu_command::TabRequest;
use xiu_core::controls::NewTabs;
use xiu_core::found::{Drive, Host, Listed, Room};
use xiu_core::profiles::Offer;
use xiu_core::recent::{FileKind, Recent, Recents};
use xiu_pty::lifecycle::Kind;

const SIZE: (u32, u32) = (900, 700);

/// A window as it opens, without a screen. `prepare` sets what was kept before.
fn opened_with(prepare: impl FnOnce(&mut Shell)) -> Xiu<()> {
    let mut x = empty_ui(WakeSender::new((), |_, _| true));
    x.html.loader = crate::page::loading::Loader::fixed();
    x.html.writer = Writer::fixed();
    x.pointer.set_size(SIZE);
    let shell = x.shell.as_mut().unwrap();
    shell.set_overlay(false);
    shell.set_offers(vec![]);
    prepare(shell);
    let _ = shell.take_profile_change();
    x.start_text();
    x.sync_surfaces();
    x
}

fn opened() -> Xiu<()> {
    opened_with(|_| {})
}

fn profile(shell: &mut Shell, words: &str) {
    let args = words.splitn(4, ' ').map(String::from).collect::<Vec<_>>();
    shell.profile_command(&args).unwrap();
}

fn host(starter: &dyn Starter) -> Launchers<'_> {
    Launchers {
        shell: starter,
        wsl: starter,
        ssh: starter,
        telnet: starter,
    }
}

/// A key as the window takes it. Whether it reached the page.
fn key(x: &mut Xiu<()>, name: &str) -> bool {
    let mut k = stroke(name, name);
    if name.chars().count() == 1 {
        k.text = Some(name.into());
    }
    let route = x.route_stroke(&k, false, false);
    x.follow_overlay();
    route == TabKey::Consumed
}

fn write(x: &mut Xiu<()>, words: &str) {
    for c in words.chars() {
        assert!(key(x, &c.to_string()), "{c}");
    }
}

fn field(x: &Xiu<()>, id: &str) -> String {
    let page = x.html.source.as_ref().unwrap().lock().unwrap();
    page.field(id)
}

/// The words of what was chosen and is not opened yet.
fn chosen(x: &Xiu<()>) -> Option<&str> {
    x.html.chosen.as_ref().map(|chosen| chosen.words.as_str())
}

fn take_chosen(x: &mut Xiu<()>) -> Option<String> {
    x.html.chosen.take().map(|chosen| chosen.words)
}

fn picker(x: &Xiu<()>) -> &Picker {
    x.html.picker.as_ref().unwrap()
}

/// The names of the cards that are seen, in their order.
fn cards(x: &Xiu<()>) -> Vec<String> {
    let page = x.html.source.as_ref().unwrap().lock().unwrap();
    let ids = page.ids().into_iter().map(|(id, _)| id);
    ids.filter_map(|id| id.strip_prefix("card")?.parse::<usize>().ok())
        .map(|at| picker(x).model.cards[at].name.clone())
        .collect()
}

fn host_named(name: &str, user: Option<&str>, port: u16) -> Host {
    Host {
        name: name.into(),
        host_name: format!("{name}.example.test"),
        user: user.map(str::to_owned),
        port,
    }
}

fn drive(path: &str, label: &str, full: Option<u64>) -> [Found; 2] {
    let listed = Listed {
        drive: Drive {
            path: path.into(),
            label: String::new(),
            room: None,
            far: false,
        },
        may_be_empty: false,
    };
    let room = |full| Room {
        free: 100 - full,
        all: 100,
    };
    let said = full.map(|full| (label.to_owned(), room(full)));
    [Found::Drives(vec![listed]), Found::Drive(path.into(), said)]
}

/// As if the threads that look had found this.
fn find(x: &mut Xiu<()>, found: impl IntoIterator<Item = Found>) {
    for one in found {
        x.html.finder.found.take(one);
    }
    x.follow_overlay();
}

const HOME: &str = if cfg!(windows) {
    concat!(r"C:\Users\", "ada")
} else {
    concat!("/home/", "ada")
};
const ROOT_DRIVE: &str = if cfg!(windows) { r"C:\" } else { "/" };

fn debian(shell: &mut Shell) {
    shell.set_offers(vec![Offer {
        label: "WSL: Debian".into(),
        url: "wsl://".into(),
        program: String::new(),
        args: vec!["-d".into(), "Debian".into()],
    }]);
}

fn focus(x: &Xiu<()>) -> Option<String> {
    let page = x.html.source.as_ref().unwrap().lock().unwrap();
    page.focused_id()
}

/// Every name that can be used on the page, in its order.
fn names(x: &Xiu<()>) -> Vec<String> {
    let page = x.html.source.as_ref().unwrap().lock().unwrap();
    let mut names: Vec<String> = page.regions().iter().map(|r| r.name.clone()).collect();
    names.dedup();
    names
}

/// The middle of what has this name, in the window.
fn place(x: &Xiu<()>, name: &str) -> (f64, f64) {
    let mut page = x.html.source.as_ref().unwrap().lock().unwrap();
    let (top, bottom) = x.page_room();
    let height = SIZE.1 - top - bottom;
    page.layout([SIZE.0 as f32, height as f32], 1.).unwrap();
    // What a pop-up covers is there, but cannot be used.
    let region = page
        .regions()
        .iter()
        .find(|r| r.name.starts_with(name) && !page.disabled(r));
    let node = region.unwrap_or_else(|| panic!("{name}")).node;
    let down = page.regions().iter().find(|r| r.node == node).unwrap();
    let below = down.bounds.y;
    let most = (page.document_size()[1] - height as f32).max(0.);
    page.set_scroll([0., (below - 100.).clamp(0., most)]);
    let up = page.origin().unwrap()[1];
    let b = page
        .regions()
        .iter()
        .find(|r| r.node == node)
        .unwrap()
        .bounds;
    (
        f64::from(b.x + b.width / 2.),
        f64::from(b.y + b.height / 2. - up) + f64::from(top),
    )
}

fn click(x: &mut Xiu<()>, name: &str) {
    x.widget_pointer.point = Some(place(x, name));
    for state in [ElementState::Pressed, ElementState::Released] {
        assert!(x.html_pointer(
            &WindowEvent::MouseInput {
                device_id: DeviceId::dummy(),
                state,
                button: MouseButton::Left,
            },
            1
        ));
    }
    x.follow_overlay();
}

fn finish(x: &mut Xiu<()>) {
    let limit = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while x.html.pending.is_some() {
        assert!(std::time::Instant::now() < limit);
        x.poll_html(0, &mut None);
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

fn row(x: &Xiu<()>) -> Vec<(u64, String)> {
    let slots = x.surfaces.tabs.order.iter();
    slots.map(|s| (s.id, s.name().to_owned())).collect()
}

#[test]
fn a_new_window_has_the_page_as_its_first_tab_and_a_choice_turns_that_tab() {
    let (starter, ports) = stand_in(Kind::Linux, std::io::sink());
    let mut x = opened();
    assert_eq!(row(&x), [(1, "New".into())]);
    assert_eq!(x.surfaces.active_id(), 1);
    assert_eq!(x.surfaces.tabs.summaries()[0].state, "new");
    assert!(x.html_visible() && !x.shown() && x.tip().is_none());
    assert_eq!(x.surfaces.marked(x.shown()), 1, "λ is not red");
    assert_eq!(focus(&x).as_deref(), Some("line"));
    assert_eq!(x.front_title(), "New tab");
    assert_eq!(starter.calls(), 0);
    // Nothing typed there reaches the shell, and the input method writes there, too.
    write(&mut x, "a");
    assert!(x.ime_enabled(xiu_term::layout::Layout::System, false));
    x.ime_event(Ime::Commit("か".into()));
    assert_eq!(field(&x, "line"), "aか");
    assert_eq!(x.shell.as_ref().unwrap().input().0, "");
    for _ in 0..2 {
        assert!(key(&mut x, "Backspace"));
    }
    // Enter on the empty line opens the default profile in that tab.
    assert!(key(&mut x, "Enter"));
    assert!(x.open_chosen(&host(&starter)));
    assert_eq!(starter.calls(), 1);
    assert_eq!((row(&x).len(), x.surfaces.active_id()), (1, 1));
    assert_ne!(row(&x)[0].1, "New");
    assert!(x.shown() && x.tab_visible() && !x.html_visible());
    assert!(x.html.source.is_none() && x.surfaces.page_name.is_none());
    // The key that is still held does not go on in the shell.
    let mut held = stroke("Enter", "Enter");
    held.repeat = true;
    assert_eq!(x.route_stroke(&held, false, false), TabKey::Consumed);
    drop(ports);

    // The next new tab is that page again, beside the session.
    x.new_tab(true, &host(&starter));
    x.sync_surfaces();
    assert_eq!(row(&x)[1], (2, "New".into()));
    assert!(x.html_visible() && field(&x, "line").is_empty());
}

#[test]
fn no_switch_of_the_text_is_played_between_a_page_and_a_session() {
    let (starter, _ports) = stand_in(Kind::Linux, std::io::sink());
    let mut x = opened();
    x.animation = true;
    assert_eq!(x.tube_level(0), None);
    x.open_text("default", &host(&starter));
    assert!(x.shown() && x.tube_level(10).is_none());
    x.new_tab(true, &host(&starter));
    assert!(!x.shown() && x.tube_level(20).is_none() && !x.surfaces.fading);
}

#[test]
fn digits_and_suggestions_choose_what_the_line_would_open() {
    let work = |shell: &mut Shell| {
        profile(shell, "new work ssh://ada@example.test");
        profile(shell, "new workshop shell://");
    };
    // A digit on the empty line is a card. The default has the first place.
    let mut x = opened_with(work);
    assert!(key(&mut x, "2"));
    assert_eq!(chosen(&x), Some("work"));
    // One that no card has is text, and so is each on a line that is not empty.
    let mut x = opened_with(work);
    write(&mut x, "92");
    assert_eq!((field(&x, "line").as_str(), chosen(&x)), ("92", None));

    let mut x = opened_with(work);
    x.shell
        .as_mut()
        .unwrap()
        .opened_by_hand(Recent::Address("ssh://eve@work.test".into()));
    x.follow_overlay();
    write(&mut x, "WOR");
    let rows = ["work", "workshop", "ssh://eve@work.test"];
    assert_eq!(picker(&x).rows, rows);
    let shown = names(&x);
    assert!(shown.iter().any(|name| name == "ssh://eve@work.test"));
    for (name, line) in [
        ("ArrowDown", "work"),
        ("ArrowDown", "workshop"),
        ("ArrowUp", "work"),
        ("ArrowUp", "ssh://eve@work.test"),
    ] {
        assert!(key(&mut x, name));
        assert_eq!(field(&x, "line"), line);
        assert_eq!(x.html.picker.as_ref().unwrap().rows, rows, "{line}");
        assert_eq!(focus(&x).as_deref(), Some("line"));
    }
    assert!(key(&mut x, "Enter"));
    assert_eq!(chosen(&x), Some("ssh://eve@work.test"));
    // What is typed on goes behind it, and is suggested for anew.
    write(&mut x, "x");
    assert_eq!(field(&x, "line"), concat!("ssh://eve@work.test", "x"));
    assert!(x.html.picker.as_ref().unwrap().rows.is_empty());
}

#[test]
fn every_choice_is_the_words_that_the_line_would_take() {
    let prepare = |shell: &mut Shell| {
        debian(shell);
        shell.restore_recents(Some("on a:ssh://ada@example.test"));
    };
    let mut x = opened_with(prepare);
    find(&mut x, drive(ROOT_DRIVE, "", None));
    // A drive opens in the tab, by its address.
    let folder = if cfg!(windows) {
        "file:///C:/"
    } else {
        "file:///"
    };
    let folder = folder.to_owned();
    let mut choices = vec![
        ("default,", "default"),
        ("example.test,", "ssh://ada@example.test"),
        ("Drive", folder.as_str()),
    ];
    if cfg!(windows) {
        choices.push(("Debian,", "WSL: Debian"));
    }
    for (name, words) in choices {
        click(&mut x, name);
        assert_eq!(take_chosen(&mut x).as_deref(), Some(words), "{name}");
    }
    // The parts of each kind and the whole address are one: whichever is typed, the other follows.
    let (path, page) = if cfg!(windows) {
        (r"C:\a b", r"C:\a b\notes.html")
    } else {
        ("/a b", "/a b/notes.html")
    };
    let as_folder = if cfg!(windows) {
        "file:///C:/a b"
    } else {
        "file:///a b"
    };
    let quoted = format!("\"{page}\"");
    let mut kinds: Vec<(&str, &[&str], &str)> = vec![
        ("ssh", &["ada", "a.test", ""], "ssh://ada@a.test"),
        ("ssh", &["ada", "a.test", "2222"], "ssh://ada@a.test:2222"),
        ("telnet", &["b.test", ""], "telnet://b.test"),
        ("telnet", &["::1", "2323"], "telnet://[::1]:2323"),
        ("files", std::slice::from_ref(&path), as_folder),
        ("sftp", &["eve", "c.test", "", ""], "sftp://eve@c.test"),
        (
            "sftp",
            &["eve", "c.test", "2200", "/srv/a b"],
            "sftp://eve@c.test:2200/srv/a b",
        ),
        (
            "sshfs",
            &["eve", "c.test", "", "/srv"],
            "sshfs://eve@c.test/srv",
        ),
        ("ftp", &["", "d.test", "", ""], "ftp://d.test"),
        ("ftp", &["", "d.test", "2100", ""], "ftp://d.test:2100"),
        ("ftp", &["ada", "::1", "", "/pub"], "ftp://ada@[::1]/pub"),
        ("smb", &["box", "", ""], "smb://box"),
        ("smb", &["box", "films", ""], "smb://box/films"),
        (
            "smb",
            &["10.0.0.2", "my films", "old/a b"],
            "smb://10.0.0.2/my films/old/a b",
        ),
        ("site", &["a.test/b"], "https://a.test/b"),
    ];
    if cfg!(windows) {
        kinds.push(("linux", &["Debian", "ada"], "WSL: ada@Debian"));
        kinds.push(("linux", &["Debian", ""], "WSL: Debian"));
    }
    for (kind, parts, words) in kinds {
        let mut x = opened_with(debian);
        x.press_picker(&format!("tile:{kind}"));
        for (at, part) in parts.iter().enumerate() {
            x.focus_picker(&format!("part{at}"));
            write(&mut x, part);
        }
        assert_eq!(field(&x, "whole"), words, "{kind}");
        assert!(key(&mut x, "Enter"));
        assert_eq!(take_chosen(&mut x).as_deref(), Some(words), "{kind}");
        // The same address by itself, as it is pasted.
        let mut x = opened_with(debian);
        x.press_picker(&format!("tile:{kind}"));
        x.focus_picker("whole");
        x.html_send(Command::Engine(Input::Text(words.into())));
        x.follow_overlay();
        for (at, part) in parts.iter().enumerate() {
            assert_eq!(field(&x, &format!("part{at}")), *part, "{kind} {at}");
        }
        x.press_picker("go");
        assert_eq!(take_chosen(&mut x).as_deref(), Some(words), "{kind}");
    }
    let mut x = opened();
    x.press_picker("tile:file");
    write(&mut x, &quoted);
    assert!(key(&mut x, "Enter"));
    assert_eq!(take_chosen(&mut x).as_deref(), Some(page));
    // Files with nothing typed are those of all of this computer.
    let mut x = opened();
    x.press_picker("tile:files");
    x.press_picker("go");
    assert_eq!(take_chosen(&mut x).as_deref(), Some("file://"));
    // What is missing is said, and nothing opens. Another window has another folder, so half a path is none.
    for (kind, typed) in [
        ("ssh", "a.test"),
        ("telnet", ""),
        ("site", ""),
        ("files", "notes"),
        ("files", "sftp://ada@a.test"),
        ("sftp", ""),
        ("sftp", "c.test/srv"),
        ("sshfs", "c.test"),
        ("ftp", ""),
        ("ftp", "ada@/pub"),
        ("smb", ""),
        ("smb", "smb:///films"),
        ("smb", "smb://ada:SECRET@box/films"),
        ("file", "notes.html"),
    ] {
        let mut x = opened();
        x.press_picker(&format!("tile:{kind}"));
        x.focus_picker("whole");
        write(&mut x, typed);
        x.press_picker("go");
        assert!(x.surfaces.message.take().is_some(), "{kind}");
        assert!(chosen(&x).is_none() && picker(&x).pop.is_some());
    }
    // A refused address leaves the page as it is, and is not one of the last sessions.
    let mut x = opened();
    click(&mut x, "Address or name");
    write(&mut x, "https://ada:key@a.test/");
    key(&mut x, "Enter");
    assert!(x.open_chosen(&host(&OnceStarter::unavailable())));
    assert!(x.surfaces.message.is_some() && x.surfaces.picker() == Some(1));
    // Nor is a name that nothing has.
    x.open_text("nobody", &host(&OnceStarter::unavailable()));
    assert!(x.surfaces.message.is_some() && x.surfaces.picker() == Some(1));
    assert!(x.shell.as_ref().unwrap().recents().list().is_empty());
}

#[test]
fn a_website_opens_in_the_browser_and_only_its_host_is_kept() {
    let mut x = opened();
    x.open_text(
        "https://a.test/reset?key=SECRET",
        &host(&OnceStarter::unavailable()),
    );
    assert_eq!(x.viewer_actions.len(), 1);
    assert_eq!((row(&x).len(), x.surfaces.picker()), (1, None));
    let shell = x.shell.as_mut().unwrap();
    assert_eq!(shell.take_recents_change(), None, "kept at once");
    let kept = |x: &Xiu<()>| x.store.load_recent().unwrap().unwrap();
    assert_eq!(kept(&x), "on a:https://a.test");
    // Shown on the next page, and cleared there.
    x.new_tab(true, &host(&OnceStarter::unavailable()));
    x.follow_overlay();
    assert_eq!(cards(&x), ["a.test", "default"], "the last one is first");
    click(&mut x, "Clear the list");
    assert_eq!(kept(&x), "on");
    x.follow_overlay();
    assert_eq!(cards(&x), ["default"]);
    assert!(x.shell.as_ref().unwrap().recents().list().is_empty());
}

#[test]
fn the_last_sessions_are_those_of_all_windows() {
    let none = OnceStarter::unavailable();
    let old = "on a:https://old.test";
    let mut x = opened_with(|shell| shell.restore_recents(Some(old)));
    let kept = |x: &Xiu<()>| x.store.load_recent().unwrap().unwrap();
    // Another window forgot them, and opened something else.
    x.store.save_recent("on p:work").unwrap();
    x.open_text("https://new.test/", &host(&none));
    assert_eq!(kept(&x), "on a:https://new.test p:work");
    // Another one switched them off: nothing is kept here either, by the page or by the command.
    x.store.save_recent("off").unwrap();
    x.tab_request(
        TabRequest::Open("https://b.test/".into()),
        true,
        &host(&none),
    );
    assert_eq!(kept(&x), "off");
    assert!(!x.shell.as_ref().unwrap().recents().on());
    // What a program opened is not somebody's choice.
    x.store.save_recent("on").unwrap();
    for (local, words) in [(false, "on"), (true, "on a:shell://")] {
        x.surfaces.message = None;
        let (starter, _ports) = stand_in(Kind::Linux, std::io::sink());
        x.tab_request(TabRequest::Open("shell://".into()), local, &host(&starter));
        assert_eq!(kept(&x), words, "{:?}", x.surfaces.message);
    }
}

#[test]
fn what_an_input_method_has_not_committed_is_not_written_for_good() {
    let mut x = opened();
    write(&mut x, "a");
    x.ime_event(Ime::Preedit("k".into(), None));
    assert!(x.composing);
    // The distributions are found meanwhile.
    x.shell
        .as_mut()
        .unwrap()
        .opened_by_hand(Recent::Wsl("Debian".into()));
    x.follow_overlay();
    x.ime_event(Ime::Preedit("ka".into(), None));
    x.ime_event(Ime::Preedit(String::new(), None));
    x.ime_event(Ime::Commit("か".into()));
    x.follow_overlay();
    assert_eq!(field(&x, "line"), "aか");
    assert_eq!(cards(&x), ["default", "Debian"]);
}

#[test]
fn a_page_that_the_start_names_is_the_first_tab_whatever_the_settings_open() {
    let tmp = Folder::new();
    let path = tmp.page("<title>One</title><p>First</p>");
    let settings: [fn(&mut Shell); 3] = [
        |_| {},
        |shell| shell.set_new_tabs(NewTabs::Default),
        |shell| {
            profile(shell, "new work shell://");
            profile(shell, "set default startup work");
        },
    ];
    for (at, prepare) in settings.into_iter().enumerate() {
        let mut x = empty_ui(WakeSender::new((), |_, _| true));
        if at == 0 {
            x.store = std::rc::Rc::new(On);
        }
        x.html.loader = crate::page::loading::Loader::fixed();
        x.html.writer = Writer::fixed();
        x.pointer.set_size(SIZE);
        x.html.startup = Some(path.clone());
        prepare(x.shell.as_mut().unwrap());
        x.start_text();
        x.start_html();
        let (starter, _ports) = stand_in(Kind::Linux, std::io::sink());
        x.startup(&host(&starter));
        assert_eq!(starter.calls(), 0, "no session beside it");
        x.sync_surfaces();
        finish(&mut x);
        x.follow_overlay();
        assert_eq!(row(&x), [(1, "index.html".into())]);
        assert!(x.html_visible() && x.surfaces.active_id() == 1);
        // Nobody opened it on the page of a new tab.
        assert_eq!(x.store.load_recent().unwrap(), None);
    }
}

#[test]
fn a_page_from_a_file_presses_nothing_of_the_window() {
    let tmp = Folder::new();
    let mut x = opened();
    let path = tmp.page(
        "<title>New tab</title><button data-press=always>Always</button>
         <button data-press=line>Open</button><input id=line autofocus data-enter=line>",
    );
    x.open_html(path.clone());
    finish(&mut x);
    x.follow_overlay();
    // The tab has turned into the page, and says whose it is.
    assert_eq!(row(&x), [(1, "index.html".into())]);
    assert_eq!(x.surfaces.tabs.summaries()[0].state, "page");
    assert_eq!(x.front_title(), "index.html   New tab");
    assert!(x.html_visible() && x.html.picker.is_none());
    for name in ["Always", "Open"] {
        click(&mut x, name);
        assert!(x.html.chosen.is_none());
    }
    x.html_send(Command::Engine(Input::Key(Key::Tab)));
    for name in ["1", "Enter", "Escape"] {
        key(&mut x, name);
        assert!(x.html.chosen.is_none(), "{name}");
        assert_eq!(row(&x).len(), 1);
    }
    // Nor does the page itself ask for anything, at whatever has the focus.
    for _ in 0..4 {
        let mut page = x.html.source.as_ref().unwrap().lock().unwrap();
        page.send(Command::Engine(Input::Key(Key::Tab)));
        for press in [Key::Enter, Key::Space] {
            let asked = page.send(Command::Engine(Input::Key(press))).press;
            assert_eq!(asked, None, "{:?}", page.focused_id());
        }
    }
    let shell = x.shell.as_mut().unwrap();
    assert_eq!(shell.new_tabs(), NewTabs::Page);
    let kept = x.store.load_recent().unwrap().unwrap();
    assert!(kept.starts_with("on f:") && kept.ends_with("index.html"));
}

#[test]
fn each_tab_keeps_its_page_and_what_was_typed_there() {
    let tmp = Folder::new();
    let none = OnceStarter::unavailable();
    let mut x = opened();
    write(&mut x, "abc");
    x.new_tab(true, &host(&none));
    x.follow_overlay();
    assert_eq!(field(&x, "line"), "");
    write(&mut x, "z");
    x.choose(1);
    x.follow_overlay();
    assert_eq!(
        (field(&x, "line").as_str(), focus(&x).unwrap().as_str()),
        ("abc", "line")
    );
    // A page of a file from there, then a second one from a terminal's side.
    x.open_html(tmp.page("<title>One</title><p>First</p>"));
    // Somebody goes on meanwhile: the page does not come in front of that.
    x.choose(2);
    finish(&mut x);
    x.follow_overlay();
    assert_eq!(
        (x.surfaces.active_id(), field(&x, "line").as_str()),
        (2, "z")
    );
    assert_eq!(row(&x)[0].1, "index.html");
    x.choose(1);
    assert!(x.html_visible() && x.surfaces.page_name.as_deref() == Some("index.html   One"));
    // Closing the page closes its tab.
    let mut close = stroke("KeyH", "H");
    close.mods = ModifiersState::CONTROL | ModifiersState::SHIFT;
    assert_eq!(x.route_stroke(&close, false, false), TabKey::Consumed);
    x.follow_overlay();
    assert_eq!(row(&x), [(2, "New".into())]);
    assert_eq!(field(&x, "line"), "z");
    // On the page of a new tab the same key does nothing, and its menu does not offer it.
    x.chrome_keys.clear();
    x.route_stroke(&close, false, false);
    assert_eq!(row(&x).len(), 1);
    assert!(x.window_menu().items.iter().all(|i| i.id != "html.close"));
}

#[test]
fn the_window_is_never_without_a_tab_and_the_last_page_stays() {
    let (starter, _ports) = stand_in(Kind::Linux, std::io::sink());
    let mut x = opened();
    x.close_child(1);
    assert_eq!(row(&x), [(1, "New".into())]);
    assert!(x.surfaces.message.take().is_some());
    assert!(key(&mut x, "Escape"));
    assert_eq!((row(&x).len(), x.surfaces.active_id()), (1, 1));
    // After the last session there is the page again, and in front.
    x.open_text("default", &host(&starter));
    let (console, _shell) = stand_in(Kind::Linux, std::io::sink());
    x.startup(&host(&console));
    assert_eq!((console.calls(), x.surfaces.active_id()), (1, 1));
    x.retire(1);
    x.sync_surfaces();
    assert_eq!(row(&x), [(2, "New".into())]);
    assert!(x.html_visible() && x.surfaces.active_id() == 2);
    assert_eq!(focus(&x).as_deref(), Some("line"));
    // The window itself closes all the same.
    let mut x = opened();
    assert!(x.request_next_close(CloseTarget::Window));
}

#[test]
fn esc_goes_back_to_where_one_was() {
    let none = OnceStarter::unavailable();
    let mut x = opened();
    for _ in 0..2 {
        x.new_tab(true, &host(&none));
    }
    x.choose(1);
    x.new_tab(true, &host(&none));
    x.follow_overlay();
    assert_eq!(x.surfaces.active_id(), 4);
    assert!(key(&mut x, "Escape"));
    assert_eq!((x.surfaces.active_id(), row(&x).len()), (1, 3));
    // From Root one comes back to it, and its text is shown.
    x.choose(ROOT);
    x.new_tab(true, &host(&none));
    x.follow_overlay();
    assert!(key(&mut x, "Escape"));
    assert_eq!((x.surfaces.active_id(), row(&x).len()), (ROOT, 3));
    assert!(x.shown());
}

#[test]
fn the_console_is_put_away_behind_the_tab_and_says_when_it_printed() {
    let mut x = opened();
    let h = Harness::numbered(CONSOLE, Kind::Linux);
    x.surfaces.attempted = true;
    x.choose(CONSOLE);
    x.surfaces.attach(h.tab);
    x.follow_overlay();
    let none = OnceStarter::unavailable();
    let host = host(&none);
    let print = |x: &mut Xiu<()>| {
        let tab = x.surfaces.get_mut(CONSOLE).unwrap();
        tab.state.with(|s| {
            use xiu_pty::session::Feed;
            s.feed(b"news", &mut Vec::new());
        });
        x.follow_overlay();
    };
    print(&mut x);
    assert!(x.shown() && !x.surfaces.news);
    // λ again, the key and the menu's switch are one.
    for away in 0..2 {
        if away == 0 {
            x.use_bar(Bar::Select(CONSOLE), &host);
        } else {
            assert!(x.switch_overlay().is_some());
        }
        x.follow_overlay();
        assert_eq!((x.surfaces.active_id(), x.shown()), (1, false));
        assert_eq!(x.surfaces.marked(x.shown()), 1);
        assert!(x.html_visible() && !x.surfaces.news);
        print(&mut x);
        assert!(x.surfaces.news, "a sign on λ");
        // The last tab stays, and Esc or the key brings the console back as it was.
        if away == 0 {
            assert!(key(&mut x, "Escape"));
        } else {
            assert!(x.switch_overlay().is_some());
        }
        x.follow_overlay();
        assert_eq!((x.surfaces.active_id(), x.shown()), (CONSOLE, true));
        assert!(!x.surfaces.news && row(&x).len() == 1);
        assert!(x.surfaces.tabs.as_ref().is_some_and(|tab| !tab.ended()));
    }
    // A command that shows the text means the console, too.
    x.choose(1);
    x.shell.as_mut().unwrap().set_overlay(true);
    x.sync_surfaces();
    assert_eq!((x.surfaces.active_id(), x.shown()), (CONSOLE, true));
}

/// A window that plays the effect, on the page of its first tab. The console behind it was seen, with text in it.
fn before_the_console() -> Xiu<()> {
    let mut x = opened();
    let h = Harness::numbered(CONSOLE, Kind::Linux);
    h.tab.state.with(|s| s.term.advance(b"$ "));
    x.surfaces.attempted = true;
    x.choose(CONSOLE);
    x.surfaces.attach(h.tab);
    // It has a look of its own.
    x.surfaces.zoom(xiu_core::grid::FontKey::Larger);
    x.choose(1);
    x.follow_overlay();
    x.animation = true;
    assert_eq!(x.frame_at(0), None);
    assert!(x.html_visible());
    // As with a renderer, which has the page.
    x.html.drawn = true;
    x
}

/// Whose text the next frame is drawn from. None: from no terminal.
fn text_of(x: &mut Xiu<()>, now: u64) -> Option<u64> {
    let shown = x.shown();
    let frame = x.surfaces.frame(
        shown,
        true,
        now,
        &mut (),
        |_, _, look, _| look.identity,
        |_, id, _| id,
    );
    match frame {
        FrameInput::Tab(id) => Some(id),
        _ => None,
    }
}

/// `λ`, and what the circle, its key and the menu do.
const SWITCHES: [fn(&mut Xiu<()>); 2] = [
    |x| x.use_bar(Bar::Select(CONSOLE), &host(&OnceStarter::unavailable())),
    |x| assert!(x.switch_overlay().is_some()),
];

#[test]
fn over_a_page_the_console_comes_on_and_goes_off_as_without_one() {
    for switch in SWITCHES {
        let mut x = before_the_console();
        let mut now = 1000;
        let mut runs = Vec::new();
        for on in [true, false, true, false] {
            switch(&mut x);
            x.sync_surfaces();
            // The keys go where they belong at once.
            assert_eq!((x.shown(), x.html_visible()), (on, !on));
            // What is drawn is the console, in its own look, and the page stays under it.
            let start = x.frame_taking(now, 600).unwrap().level;
            assert_eq!(start, if on { 0.0 } else { 1.0 });
            assert_eq!(text_of(&mut x, now), Some(CONSOLE), "{on}");
            assert_ne!(x.surfaces.console(), Some(&Default::default()));
            assert_eq!(x.html.under, on);
            now += 600;
            runs.push(x.moving_frames(&mut now, 16).len());
            // Then the page is let go, or is alone.
            assert!(!x.html.under && x.surfaces.leaving.is_none() && !x.surfaces.fading);
            assert_eq!(text_of(&mut x, now), on.then_some(CONSOLE));
            let front = if on { CONSOLE } else { 1 };
            assert_eq!(x.surfaces.drawn_slot().unwrap().id, front);
            x.html.drawn = true;
            now += 5000;
        }
        assert_eq!(runs, [runs[2]; 4]);
        assert!(runs[0] > 20, "{runs:?}");
    }
}

#[test]
fn turned_round_over_a_page_it_goes_on_from_where_it_is_and_unseen_it_ends() {
    for switch in SWITCHES {
        let mut x = before_the_console();
        switch(&mut x);
        x.frame_at(1000);
        let half = x.frame_at(1200).unwrap();
        assert!(half.level > 0.4 && half.level < 0.5);
        // Off again, half-way: no jump, and still the console over the page.
        switch(&mut x);
        assert_eq!(x.frame_at(1200), Some(half));
        assert_eq!(text_of(&mut x, 1200), Some(CONSOLE));
        assert!(x.html_visible() && !x.html.under);
        x.html.drawn = true;
        let less = x.frame_at(1300).unwrap();
        assert!(less.level < half.level);
        switch(&mut x);
        assert_eq!(x.frame_at(1300), Some(less));
        assert!(x.html.under && x.surfaces.leaving.is_none());
        // A hidden window ends it, in both directions.
        x.end_tube();
        assert_eq!(x.frame_at(1310), None);
        assert!(!x.html.under && x.shown());
        switch(&mut x);
        assert!(x.frame_at(2000).is_some() && x.surfaces.leaving.is_some());
        x.end_tube();
        assert_eq!(x.frame_at(2010), None);
        assert!(x.surfaces.leaving.is_none() && text_of(&mut x, 2010).is_none());
    }
}

/// Goes somewhere else while the console is over the page or behind it.
type Leave = fn(&mut Xiu<()>, &Launchers<'_>);

#[test]
fn what_is_no_switch_of_the_console_plays_none_over_a_page() {
    let elsewhere: [(&str, Leave); 5] = [
        ("another tab", |x, _| x.choose(1)),
        ("a command", |x, _| {
            x.choose(1);
            x.shell.as_mut().unwrap().set_overlay(true);
            x.sync_surfaces();
        }),
        ("Esc", |x, _| {
            x.choose(1);
            x.follow_overlay();
            assert!(key(x, "Escape"));
        }),
        ("a new tab", |x, host| x.new_tab(true, host)),
        ("a choice", |x, host| {
            x.choose(1);
            x.open_text("default", host);
        }),
    ];
    for (what, leave) in elsewhere {
        // From rest, and in the middle of a switch that was played.
        for half in [false, true] {
            let (starter, _ports) = stand_in(Kind::Linux, std::io::sink());
            let mut x = before_the_console();
            SWITCHES[0](&mut x);
            assert!(x.frame_at(1000).is_some());
            if !half {
                x.frame_at(2000);
            }
            leave(&mut x, &host(&starter));
            assert_eq!(x.frame_at(2100), None, "{what} {half}");
            assert!(!x.surfaces.fading && x.surfaces.leaving.is_none());
            assert!(!x.html.under, "{what} {half}");
        }
    }
    // A session beside the page takes the place of the console that comes on, or still waits for its shell.
    for waits in [false, true] {
        let (starter, _ports) = stand_in(Kind::Linux, std::io::sink());
        let mut x = before_the_console();
        x.new_tab(true, &host(&starter));
        x.open_text("default", &host(&starter));
        let session = x.surfaces.active_id();
        x.choose(1);
        assert_eq!(x.frame_at(900), None);
        x.html.drawn = true;
        SWITCHES[0](&mut x);
        if waits {
            x.surfaces.text_due = Some(5000);
            let console = x.surfaces.get_mut(CONSOLE).unwrap();
            console.state.with(|s| s.term.advance(b"\x1b[2J"));
        }
        let level = [1000, 1100].map(|now| x.frame_at(now).unwrap().level);
        assert_eq!((level[1] == 0.0, x.html.under), (waits, true));
        x.choose(session);
        assert_eq!(x.frame_at(1200), None, "{waits}");
        assert!(x.shown() && !x.html.under);
    }
    // Nor does the console itself where nothing is to move.
    let (tx, _rx) = std::sync::mpsc::channel();
    let events = WakeSender::new(tx, |tx, event| tx.send(event).is_ok());
    for still in 0..3 {
        for switch in SWITCHES {
            let mut x = before_the_console();
            match still {
                0 => x.animation = false,
                1 => x.tube_effect = false,
                _ => {
                    let reduced = crate::os::VisualPreferences {
                        reduced_motion: true,
                        ..Default::default()
                    };
                    x.visuals.clone().publish(reduced, &events);
                }
            }
            for (now, on) in [(1000, true), (1010, false), (1020, true)] {
                switch(&mut x);
                assert_eq!(x.frame_at(now), None, "{still}");
                assert_eq!(text_of(&mut x, now), on.then_some(CONSOLE));
                assert!(!x.html.under && x.surfaces.leaving.is_none());
                x.html.drawn = true;
            }
        }
    }
}

/// The first click starts the console's shell, too. Without a letter on it the effect could hardly be seen.
#[test]
fn the_first_switch_waits_for_the_first_text_of_the_shell_but_not_for_long() {
    let ms = |x: &Xiu<()>| x.started.elapsed().as_millis() as u64;
    for prints in [true, false] {
        let (starter, _ports) = stand_in(Kind::Linux, std::io::sink());
        let mut x = opened();
        x.animation = true;
        assert_eq!(x.frame_at(0), None);
        SWITCHES[0](&mut x);
        let before = ms(&x);
        x.startup(&host(&starter));
        let after = ms(&x);
        assert_eq!((starter.calls(), x.surfaces.active_id()), (1, CONSOLE));
        // Dark, while the frames go on.
        for wait in [0, 16, 500, visuals::FIRST_TEXT_MS - 1] {
            assert_eq!(x.frame_at(before + wait).unwrap().level, 0.0, "{wait}");
            assert!(x.tube.unwrap().moving());
        }
        let mut now = after + visuals::FIRST_TEXT_MS;
        if prints {
            now = before + visuals::FIRST_TEXT_MS - 1;
            let tab = x.surfaces.get_mut(CONSOLE).unwrap();
            tab.state.with(|s| s.term.advance(b"$ "));
        }
        let first = x.moving_frames(&mut now, 16);
        assert!(first.len() > 20 && first[2] > 0.0, "{first:?}");
        // Never again: text that is cleared later is not waited for.
        assert!(x.surfaces.text_due.is_none());
        SWITCHES[0](&mut x);
        assert_eq!(x.moving_frames(&mut now, 16).len(), first.len());
    }
    // Put away again before anything was printed: gone at once.
    let (starter, _ports) = stand_in(Kind::Linux, std::io::sink());
    let mut x = opened();
    x.animation = true;
    x.frame_at(0);
    SWITCHES[0](&mut x);
    x.startup(&host(&starter));
    let now = ms(&x);
    assert!(x.frame_at(now).is_some());
    SWITCHES[0](&mut x);
    assert_eq!(x.frame_at(now + 1), None);
    // Without a page, from an empty text that stands there: it goes off without waiting for a letter.
    let (starter, _ports) = stand_in(Kind::Linux, std::io::sink());
    let mut x = opened_with(|shell| shell.set_new_tabs(NewTabs::Default));
    x.animation = true;
    x.startup(&host(&starter));
    let mut now = ms(&x);
    assert!(x.shown() && x.frame_at(now).is_none());
    x.shell.as_mut().unwrap().set_overlay(false);
    assert!(x.moving_frames(&mut now, 16).len() < 40);
}

/// The settings lie over the page and the text. The circle closes them, and nothing under them is played.
#[test]
fn the_circle_plays_nothing_from_under_the_settings_over_a_page() {
    let mut x = before_the_console();
    for (now, on) in [(1000, true), (1010, false)] {
        x.keyboard.page.open_keyboard();
        SWITCHES[1](&mut x);
        assert!(x.shown() == on && !x.keyboard.page.active());
        assert_eq!(x.frame_at(now), None, "{on}");
        assert!(!x.html.under && x.surfaces.leaving.is_none());
        x.html.drawn = true;
    }
}

#[test]
fn what_the_console_says_before_it_was_seen_is_no_news() {
    let (starter, ports) = stand_in(Kind::Linux, std::io::sink());
    let mut x = opened();
    x.open_text("default", &host(&OnceStarter::unavailable()));
    x.startup(&host(&starter));
    drop(ports);
    let tab = x.surfaces.get_mut(CONSOLE).unwrap();
    tab.state.with(|s| s.printed = true);
    x.follow_overlay();
    assert_eq!(x.surfaces.active_id(), 1);
    assert_eq!(x.surfaces.before, None, "nobody was in the console");
    assert!(!x.surfaces.news);
}

#[test]
fn the_page_can_be_skipped_and_brought_back() {
    let (starter, _ports) = stand_in(Kind::Linux, std::io::sink());
    let mut x = opened();
    click(&mut x, "Always open the default profile");
    assert_eq!(x.store.load_new_tabs().unwrap(), Some(NewTabs::Default));
    x.follow_overlay();
    assert!(names(&x).iter().any(|n| n.starts_with("Show this page")));
    // A new tab is that session at once.
    x.new_tab(true, &host(&starter));
    assert_eq!(starter.calls(), 1);
    assert!(x.surfaces.picker().is_none() && x.shown());
    // So is the first tab of the next window.
    let (console, _a) = stand_in(Kind::Linux, std::io::sink());
    let mut y = opened_with(|shell| shell.set_new_tabs(NewTabs::Default));
    assert!(y.surfaces.tabs.order.is_empty() && y.shown());
    y.startup(&host(&console));
    assert_eq!((row(&y).len(), y.surfaces.picker()), (1, None));
    // Another program's `tab new` does the same as the hand.
    let mut x = opened();
    x.tab_request(TabRequest::New, false, &host(&starter));
    assert_eq!(row(&x).len(), 2);
    // Its address opens a tab of its own, and leaves the page alone.
    x.tab_request(
        TabRequest::Open("shell://".into()),
        false,
        &host(&OnceStarter::unavailable()),
    );
    assert_eq!((row(&x).len(), x.surfaces.active_id()), (3, 3));
}

#[test]
fn profiles_to_open_with_the_window_stand_in_place_of_the_page() {
    let (starter, _ports) = stand_in(Kind::Linux, std::io::sink());
    let mut x = opened_with(|shell| {
        profile(shell, "new work shell://");
        profile(shell, "set default startup work");
    });
    assert!(x.shown() && x.surfaces.tabs.order.is_empty());
    x.startup(&host(&starter));
    x.sync_surfaces();
    assert_eq!(row(&x).len(), 1);
    assert!(x.surfaces.tabs.order.iter().all(|slot| !slot.picks()));
}

#[test]
fn names_from_outside_are_text_on_the_page() {
    let mut x = opened_with(|shell| {
        shell.restore_recents(Some("on f:%3cb%3e%22%27%26%e2%80%ae.html"));
    });
    assert!(
        names(&x)
            .iter()
            .any(|name| name.starts_with("<b>\"'&.html,"))
    );
    // As it stands in the line it stays in its field.
    write(&mut x, "\"'><button>");
    key(&mut x, "ArrowDown");
    assert_eq!(field(&x, "line"), "default", "no suggestion has it");
    write(&mut x, "\"'><");
    x.shell.as_mut().unwrap().clear_recents();
    x.follow_overlay();
    assert_eq!(field(&x, "line"), "default\"'><");
}

#[test]
fn a_reader_finds_the_line_and_presses_a_card() {
    let mut x = opened();
    x.surfaces.access.connect();
    show(&mut x);
    let now = tree(&x);
    let node = |name: &str| now.nodes.iter().find(|n| n.name.starts_with(name)).unwrap();
    assert!(now.nodes.iter().any(|n| n.name == "New tab"));
    let line = node("Address or name");
    assert_eq!(now.focus, Some(line.id));
    for name in ["SSH", "More about default", "Always open"] {
        node(name);
    }
    assert!(!now.nodes.iter().any(|n| n.name == "D"), "no picture");
    let card = node("default, Default \u{b7} Shell").id;
    x.access_step(0, card, Spoken::Press);
    assert_eq!(chosen(&x), Some("default"));
}

#[test]
fn the_window_can_lose_the_focus_and_the_line_has_it_again() {
    let mut x = opened();
    write(&mut x, "ab");
    x.focus_lost();
    x.follow_overlay();
    x.focused = true;
    x.follow_overlay();
    write(&mut x, "c");
    assert_eq!(field(&x, "line"), "abc");
}

/// Settings in which somebody has the shell on.
struct On;

impl xiu_core::state::PlaceStore for On {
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

#[test]
fn a_console_that_is_shown_from_the_start_has_the_page_behind_it() {
    let mut x = empty_ui(WakeSender::new((), |_, _| true));
    x.html.writer = Writer::fixed();
    x.store = std::rc::Rc::new(On);
    x.start_text();
    assert_eq!((x.surfaces.active_id(), x.shown()), (CONSOLE, true));
    assert_eq!(row(&x), [(1, "New".into())]);
    assert!(x.put_away());
    assert_eq!((x.surfaces.active_id(), x.shown()), (1, false));
}

/// A session is still there after a question about closing was refused, and so are the pages beside it.
#[test]
fn the_pages_are_there_when_the_window_is_not_closed_after_all() {
    let mut x = opened();
    let h = Harness::numbered(CONSOLE, Kind::Linux);
    x.surfaces.attempted = true;
    x.choose(CONSOLE);
    x.surfaces.attach(h.tab);
    // Whether a program runs there cannot be told, so it is asked.
    *h.running.lock().unwrap() = None;
    x.choose(1);
    x.follow_overlay();
    write(&mut x, "abc");
    assert!(!x.request_next_close(CloseTarget::Window));
    assert_eq!(row(&x), [(1, "New".into())]);
    let tab = x.surfaces.tabs.as_mut().unwrap();
    tab.answer_widget(1, menu::Action::Cancel);
    x.choose(1);
    x.follow_overlay();
    assert_eq!(field(&x, "line"), "abc");
    assert!(h.writes.try_recv().is_err());
}

const SIZES: [(&str, [f32; 2], f32); 3] = [
    ("small", [480., 700.], 1.),
    ("middle", [1200., 800.], 1.),
    ("large", [1757.6, 1483.2], 1.25),
];

/// A share has a card when this computer is connected to it or when somebody opened it before, written in either
/// way, and never because it was looked for on the network.
#[test]
fn a_connected_share_and_one_opened_before_have_one_card_each() {
    let mut x = opened_with(|shell| {
        shell.restore_recents(Some("on a:smb://Box/Films a:smb://box/music/old"));
    });
    let cards = |x: &Xiu<()>| {
        let shell = x.shell.as_ref().unwrap();
        let model = Model::of(shell, &x.html.finder.found, false, false);
        let shares = model.cards.into_iter().filter(|card| card.kind == "smb");
        shares
            .map(|card| (card.name, card.words, card.detail))
            .collect::<Vec<_>>()
    };
    let card = |name: &str, words: &str, at: &str| {
        let detail = format!("Windows share \u{b7} {at}");
        (name.to_owned(), words.to_owned(), detail)
    };
    let old = card("old", "smb://box/music/old", "box/music/old");
    let before = [card("Films", "smb://Box/Films", "Box/Films"), old.clone()];
    assert_eq!(cards(&x), before);
    let connected = ["smb://box/films", "smb://box/docs"].map(String::from);
    x.html.finder.found.take(Found::Shares(connected.to_vec()));
    // The share that is both is one card, in the place of the one that was opened.
    let after = [
        card("films", "smb://box/films", "box/films"),
        old,
        card("docs", "smb://box/docs", "box/docs"),
    ];
    assert_eq!(cards(&x), after);
    // The pop-up of the kind has its three parts, and a share written as Windows writes it fills them.
    x.press_picker("tile:smb");
    x.focus_picker("whole");
    x.html_send(Command::Engine(Input::Text(r"\\box\films\old\a".into())));
    x.follow_overlay();
    let parts = [0, 1, 2].map(|at| field(&x, &format!("part{at}")));
    assert_eq!(parts, ["box", "films", "old/a"]);
    x.press_picker("go");
    assert_eq!(
        take_chosen(&mut x).as_deref(),
        Some("smb://box/films/old/a")
    );
}

/// A page with something of every kind on it. The same on every system.
fn example(light: bool, contrast: bool) -> Picker {
    let mut x = opened_with(|shell| {
        profile(shell, "new work ssh://ada@example.test");
        profile(shell, "new notes shell://");
        profile(shell, "set notes program zeta");
        shell.restore_recents(Some("on p:work a:https://example.test"));
    });
    let found = &mut x.html.finder.found;
    found.take(Found::Home("/ada".into()));
    let hosts = [("build-01", 22), ("router", 2222)];
    let hosts = hosts.map(|(name, port)| host_named(name, Some("ada"), port));
    found.take(Found::Hosts(hosts.to_vec()));
    let drives = [("/", "System", 71), ("/data", "Data", 94)];
    let mut listed = Vec::new();
    for (path, label, full) in drives {
        let [list, said] = drive(path, label, Some(full));
        let Found::Drives(list) = list else { panic!() };
        listed.extend(list);
        found.take(said);
    }
    found.take(Found::Drives(listed));
    let shell = x.shell.as_ref().unwrap();
    let mut picker = Picker::new(Model::of(shell, &x.html.finder.found, light, contrast));
    picker.model.systems = false;
    picker
}

/// Bless with `XIU_BLESS_NEW_TAB=1`.
#[test]
fn the_page_looks_as_it_was_kept_at_three_sizes_light_and_dark() {
    let Some(gpu) = xiu_draw::headless_device() else {
        eprintln!("Skipping the pictures of a new tab: no graphics adapter");
        return;
    };
    let mut drawer = xiu_draw::Drawer::new(&gpu.device, &gpu.queue);
    let mut cache = xiu_draw::GlyphCache::for_renderer(&gpu.device, &gpu.queue);
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/pictures");
    let bless = std::env::var("XIU_BLESS_NEW_TAB").is_ok_and(|one| one == "1");
    let mut wrong = Vec::new();
    for light in [false, true] {
        for (size, viewport, scale) in SIZES {
            let html = page(&example(light, false), "line");
            let first = crate::page::viewport(viewport[0], viewport[1], scale);
            let source = Writer::fixed().write(&html, first, 1).unwrap();
            let mut page = source.lock().unwrap();
            page.layout(viewport, scale).unwrap();
            assert!(page.document_size()[0] <= viewport[0], "{size} is too wide");
            let (list, fonts, images) = page.parts();
            let (actual, report) = drawer
                .render_offscreen(list, scale, &mut cache, fonts, images)
                .unwrap();
            assert_eq!(report.skipped, xiu_draw::Skipped::default());
            let look = if light { "light" } else { "dark" };
            let name = format!("new-tab-{size}-{look}");
            let path = root.join(format!("{name}.png"));
            if bless {
                std::fs::create_dir_all(&root).unwrap();
                pictures::write_png(&path, &actual);
                continue;
            }
            let kept = pictures::read_png(&path);
            let same =
                kept.and_then(|kept| pictures::compare(&name, &scale.to_string(), &kept, &actual));
            wrong.extend(same.err());
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The caret and the hints have the page's colours from the first frame on, and after each change.
#[test]
fn the_caret_and_the_hints_are_seen_on_a_dark_ground() {
    use lhtml_engine::display_list::DisplayItem;
    let mut x = opened();
    let c = colours(false, false);
    x.press_picker("tile:telnet");
    for typed in ["", "a"] {
        write(&mut x, typed);
        let mut page = x.html.source.as_ref().unwrap().lock().unwrap();
        let list = page.parts().0;
        let hex =
            |c: lhtml_engine::display_list::Color| format!("#{:02x}{:02x}{:02x}", c.r, c.g, c.b);
        let caret = list.items.iter().rev().find_map(|item| match item {
            DisplayItem::Rect { rect, color, .. } if rect.width == 1. => Some(hex(*color)),
            _ => None,
        });
        assert_eq!(caret.as_deref(), Some(c.ink));
        // The square line of the engine is not seen beside the page's own round one.
        let square = list.items.iter().any(|item| {
            matches!(item, DisplayItem::Border { colors, .. } if hex(colors.top) == "#3778d2" && colors.top.a > 0)
        });
        assert!(!square);
        let hint = list.items.iter().find_map(|item| match item {
            DisplayItem::Text(run) if run.text == "Port" && run.size == 15. => Some(hex(run.color)),
            _ => None,
        });
        assert_eq!(hint.as_deref(), Some(c.quiet));
    }
}

/// Every text on its ground, for people who see less: 4.5 to 1, and 7 to 1 under high contrast.
#[test]
fn the_colours_can_be_read() {
    let light = |hex: &str| {
        let part = |at: usize| {
            let c = f64::from(u8::from_str_radix(&hex[at..at + 2], 16).unwrap()) / 255.;
            if c <= 0.03928 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * part(1) + 0.7152 * part(3) + 0.0722 * part(5)
    };
    for (lit, contrast, least) in [
        (false, false, 4.5),
        (true, false, 4.5),
        (false, true, 7.),
        (true, true, 7.),
    ] {
        let c = colours(lit, contrast);
        for (ink, ground) in [
            (c.ink, c.ground),
            (c.ink, c.panel),
            (c.quiet, c.ground),
            (c.quiet, c.panel),
            (c.on_mark, c.mark),
        ] {
            let (a, b) = (light(ink), light(ground));
            let ratio = (a.max(b) + 0.05) / (a.min(b) + 0.05);
            assert!(ratio >= least, "{ink} on {ground}: {ratio}");
        }
    }
    for ground in PICTURES.iter().chain([&PLATE]) {
        let ratio = (light(LETTERS) + 0.05) / (light(ground) + 0.05);
        assert!(ratio >= 4.5, "{ground}: {ratio}");
    }
}

fn many(names: &[&str]) -> [Found; 1] {
    let hosts = names.iter().map(|name| host_named(name, Some("ada"), 22));
    [Found::Hosts(hosts.collect())]
}

#[test]
fn a_tile_opens_a_pop_up_that_connects_or_is_closed_and_keeps_what_was_typed() {
    let mut x = opened();
    find(&mut x, many(&["alpha", "beta"]));
    let shown = names(&x);
    for name in ["Shell", "SSH", "Telnet", "Files", "Website", "Page or file"] {
        assert!(shown.iter().any(|n| n == name), "{name}");
    }
    assert!(!shown.iter().any(|n| n.starts_with("Linux")), "none here");
    // One click on a place connects.
    click(&mut x, "SSH");
    click(&mut x, "beta,");
    assert_eq!(take_chosen(&mut x).as_deref(), Some("ssh://ada@beta"));
    // So does Enter. An arrow brings the place into the parts first.
    let first = focus(&x).unwrap();
    let at = |name: &str| picker(&x).model.cards.iter().position(|c| c.name == name);
    let (alpha, beta) = (at("alpha").unwrap(), at("beta").unwrap());
    assert_eq!(first, format!("place{beta}"));
    assert!(key(&mut x, "ArrowUp"));
    assert_eq!(focus(&x).unwrap(), format!("place{alpha}"));
    assert_eq!(field(&x, "part1"), "alpha");
    assert!(key(&mut x, "Enter"));
    assert_eq!(take_chosen(&mut x).as_deref(), Some("ssh://ada@alpha"));
    // It can be changed before it opens.
    click(&mut x, "Change beta");
    assert_eq!(field(&x, "whole"), "ssh://ada@beta");
    click(&mut x, "Port");
    write(&mut x, "2200");
    click(&mut x, "Connect");
    assert_eq!(take_chosen(&mut x).as_deref(), Some("ssh://ada@beta:2200"));
    // Nothing under it can be used meanwhile, and Tab stays in it.
    {
        let page = x.html.source.as_ref().unwrap().lock().unwrap();
        let mut under = page.regions().iter().filter(|r| r.name == "Telnet");
        assert!(under.all(|tile| page.disabled(tile)));
    }
    for _ in 0..12 {
        assert!(key(&mut x, "Tab"));
        let id = focus(&x).unwrap_or_default();
        assert!(!id.starts_with("tile") && !id.starts_with("card") && id != "line");
    }
    // Esc closes the pop-up and not the tab, and so does a click beside it. What was typed is there again.
    for beside in [false, true] {
        assert!(picker(&x).pop.is_some());
        if beside {
            x.widget_pointer.point = Some((8., f64::from(SIZE.1) - 60.));
            for state in [ElementState::Pressed, ElementState::Released] {
                x.html_pointer(
                    &WindowEvent::MouseInput {
                        device_id: DeviceId::dummy(),
                        state,
                        button: MouseButton::Left,
                    },
                    1,
                );
            }
            x.follow_overlay();
        } else {
            assert!(key(&mut x, "Escape"));
        }
        assert!(picker(&x).pop.is_none() && row(&x).len() == 1);
        assert_eq!(focus(&x).as_deref(), Some("tile-ssh"));
        x.press_picker("tile:ssh");
        assert_eq!(field(&x, "part2"), "2200");
        assert_eq!(field(&x, "whole"), "ssh://ada@beta:2200");
    }
    // A press inside it, on nothing, leaves it open.
    let (left, middle) = place(&x, "alpha,");
    x.widget_pointer.point = Some((left, middle - 38.));
    for state in [ElementState::Pressed, ElementState::Released] {
        let event = WindowEvent::MouseInput {
            device_id: DeviceId::dummy(),
            state,
            button: MouseButton::Left,
        };
        assert!(x.html_pointer(&event, 1));
    }
    assert!(picker(&x).pop.is_some());
}

#[test]
fn a_wrong_or_half_typed_address_leaves_the_caret_where_it_is() {
    let mut x = opened();
    x.press_picker("tile:ssh");
    x.focus_picker("whole");
    write(&mut x, "ada@box:22");
    assert_eq!(
        [0, 1, 2].map(|at| field(&x, &format!("part{at}"))),
        ["ada", "box", "22"]
    );
    // In the middle of it, and the parts follow each letter.
    for _ in 0..3 {
        assert!(key(&mut x, "ArrowLeft"));
    }
    write(&mut x, "es");
    assert_eq!(field(&x, "whole"), "ada@boxes:22");
    assert_eq!(field(&x, "part1"), "boxes");
    assert_eq!(focus(&x).as_deref(), Some("whole"));
    // The address of another kind is no reason to forget the parts.
    x.focus_picker("whole");
    write(&mut x, "://");
    assert_eq!(field(&x, "part1"), "boxes");
}

thread_local! {
    static HANDED: std::cell::RefCell<Vec<(String, String)>> = const { std::cell::RefCell::new(Vec::new()) };
}

static MADE_UP: [KindRow; 1] = [KindRow {
    id: "made",
    name: "Made up",
    title: "Open what is made up",
    icon: "",
    works: |_| true,
    parts: &[Part {
        name: "Computer",
        hint: "",
        narrow: false,
    }],
    whole: Some("Whole address"),
    says: "",
    go: "Open",
    password: Some(|words, secret| {
        HANDED.with_borrow_mut(|all| all.push((words.into(), secret.told().into())));
    }),
    write: |parts| format!("ssh://ada@{}", parts[0]),
    read: |typed| Some(vec![typed.strip_prefix("ssh://ada@")?.into()]),
    words: |typed| Ok(typed.into()),
}];

#[test]
fn only_a_kind_that_hands_a_password_on_asks_for_one_and_it_is_nowhere_else() {
    for kind in &KINDS {
        assert!(kind.password.is_none());
        let mut x = opened();
        x.press_picker(&format!("tile:{}", kind.id));
        assert!(!names(&x).iter().any(|name| name == "Password"));
    }
    let mut x = opened();
    x.html.picker.as_mut().unwrap().kinds = &MADE_UP;
    x.press_picker("tile:made");
    write(&mut x, "a.test");
    x.focus_picker("secret");
    write(&mut x, "hunXter");
    for _ in 0..4 {
        assert!(key(&mut x, "Backspace"));
    }
    x.html_send(Command::Engine(Input::Text("ter2\n".into())));
    // Neither the page nor the address has it, and the page has no more than dots.
    assert_eq!(field(&x, "whole"), "ssh://ada@a.test");
    {
        let picker = picker(&x);
        assert_eq!(picker.pop.as_ref().unwrap().secret.told(), "hunter2");
        let html = page(picker, "secret");
        assert!(!html.contains("hun") && html.contains(&"\u{2022}".repeat(7)));
        assert_eq!(
            format!("{:?}", picker.pop.as_ref().unwrap().secret),
            "Secret"
        );
    }
    assert!(!x.html_composes(), "no input method learns it");
    // Closed, it is gone, and the rest is not.
    assert!(key(&mut x, "Escape"));
    x.press_picker("tile:made");
    assert_eq!(field(&x, "part0"), "a.test");
    assert_eq!(picker(&x).pop.as_ref().unwrap().secret.letters(), 0);
    // It is handed on once, beside the address.
    x.focus_picker("secret");
    write(&mut x, "k3y");
    assert!(key(&mut x, "Enter"));
    let (starter, _ports) = stand_in(Kind::Linux, std::io::sink());
    assert!(x.open_chosen(&host(&starter)));
    let handed = HANDED.with_borrow(Vec::clone);
    assert_eq!(handed, [("ssh://ada@a.test".into(), "k3y".into())]);
    let kept = x.store.load_recent().unwrap().unwrap_or_default();
    assert!(!kept.contains("k3y") && !kept.contains("hunter2"), "{kept}");
}

#[test]
fn there_is_one_card_for_a_place_and_those_used_last_come_first() {
    let mut x = opened_with(|shell| {
        debian(shell);
        profile(shell, "new work ssh://ada@alpha");
        let home = xiu_core::recent::Recent::Folder(HOME.into());
        shell.opened_by_hand(home);
        shell.opened_by_hand(Recent::Address("ssh://ada@beta.example.test".into()));
    });
    x.html.finder.found.take(Found::Home(HOME.into()));
    find(&mut x, drive(ROOT_DRIVE, "System", Some(95)));
    find(&mut x, many(&["alpha", "beta", "gamma"]));
    x.new_tab(true, &host(&OnceStarter::unavailable()));
    x.follow_overlay();
    let root = format!("System ({})", ROOT_DRIVE.trim_end_matches('\\'));
    let expected = [
        "beta",
        "Home folder",
        "default",
        "work",
        "Debian",
        "gamma",
        root.as_str(),
    ];
    assert_eq!(cards(&x), expected);
    let page = page(picker(&x), "line");
    assert!(page.contains("95 % full"));
    assert!(
        page.contains(&format!("Files \u{b7} {HOME}<")) && !page.contains("shell in"),
        "says what opens"
    );
    // The line knows their names, too.
    write(&mut x, "gamma");
    assert!(key(&mut x, "Enter"));
    assert_eq!(take_chosen(&mut x).as_deref(), Some("ssh://ada@gamma"));
}

#[test]
fn twelve_cards_stand_there_until_all_are_asked_for() {
    let mut x = opened();
    let hosts: Vec<String> = (0..20).map(|n| format!("h{n}")).collect();
    let hosts: Vec<&str> = hosts.iter().map(String::as_str).collect();
    find(&mut x, many(&hosts));
    assert_eq!(cards(&x).len(), 12);
    click(&mut x, "Show all (21)");
    assert_eq!(cards(&x).len(), 21);
    // The pop-up has them all, too.
    x.press_picker("tile:ssh");
    let places = |x: &Xiu<()>| {
        let page = x.html.source.as_ref().unwrap().lock().unwrap();
        let ids = page.ids().into_iter();
        ids.filter(|(id, _)| group(id) == Some("place")).count()
    };
    assert_eq!(places(&x), draw::PLACES);
    click(&mut x, "Show all (20)");
    assert_eq!(places(&x), 20);
}

#[test]
fn a_card_can_be_taken_off_the_page_for_good_and_all_put_back() {
    let mut x = opened();
    find(&mut x, many(&["alpha", "beta"]));
    let kept = |x: &Xiu<()>| x.store.load_recent().unwrap().unwrap();
    let answer = |x: &mut Xiu<()>, what| {
        let menu = menu::Action::Place(what);
        assert!(x.html_answer(MenuOutcome::Activate(menu)));
        x.follow_overlay();
    };
    // The small button, the right button and the key open the same menu.
    click(&mut x, "More about alpha");
    let ids = |x: &Xiu<()>| {
        let menu = x.surfaces.menu.as_ref().unwrap();
        assert!(menu.at.is_some());
        menu.items.iter().map(|i| i.id).collect::<Vec<_>>()
    };
    // A computer of SSH has its files, too.
    let all = [
        "place.open",
        "place.aside",
        "place.files",
        "place.change",
        "place.off",
    ];
    assert_eq!(ids(&x), all);
    assert!(x.html_answer(MenuOutcome::Back) && x.surfaces.menu.is_none());
    x.widget_pointer.point = Some(place(&x, "beta,"));
    for state in [ElementState::Pressed, ElementState::Released] {
        x.html_pointer(
            &WindowEvent::MouseInput {
                device_id: DeviceId::dummy(),
                state,
                button: MouseButton::Right,
            },
            1,
        );
    }
    assert_eq!(ids(&x), all);
    assert!(x.html_answer(MenuOutcome::Back));
    x.focus_picker("card1");
    assert!(key(&mut x, "ContextMenu"));
    assert_eq!(ids(&x), all);
    answer(&mut x, OnPlace::TakeOff);
    assert_eq!(cards(&x), ["default", "beta"]);
    assert_eq!(kept(&x), "on -ssh:ada@alpha:22");
    // It stays away on the next page, and can still be chosen in its pop-up.
    x.new_tab(true, &host(&OnceStarter::unavailable()));
    x.follow_overlay();
    assert_eq!(cards(&x), ["default", "beta"]);
    x.press_picker("tile:ssh");
    assert!(names(&x).iter().any(|name| name.starts_with("alpha,")));
    assert!(key(&mut x, "Escape"));
    click(&mut x, "Show what was taken off");
    assert_eq!(kept(&x), "on");
    assert_eq!(cards(&x), ["default", "alpha", "beta"]);
    // A profile leads to its settings.
    x.open_place_menu(0, None);
    answer(&mut x, OnPlace::Change);
    assert!(x.keyboard.page.in_preferences());
}

#[test]
fn a_place_opens_in_another_tab_and_this_page_stays() {
    let mut x = opened();
    find(&mut x, many(&["alpha"]));
    write(&mut x, "abc");
    let (starter, _ports) = stand_in(Kind::Linux, std::io::sink());
    let aside = |x: &mut Xiu<()>, starter: &dyn Starter| {
        x.open_place_menu(1, None);
        let menu = menu::Action::Place(OnPlace::Aside);
        assert!(x.html_answer(MenuOutcome::Activate(menu)));
        assert!(x.open_chosen(&host(starter)));
        x.follow_overlay();
    };
    aside(&mut x, &starter);
    assert_eq!((starter.calls(), row(&x).len()), (1, 2));
    assert_eq!((x.surfaces.active_id(), x.shown()), (2, true));
    x.choose(1);
    x.follow_overlay();
    assert_eq!(field(&x, "line"), "abc");
    // A refusal leaves no empty tab behind.
    x.html.picker.as_mut().unwrap().model.cards[1].words = "https://ada:key@a.test/".into();
    x.html.picker.as_mut().unwrap().model.cards[1].incomplete = false;
    x.press_card(1, true);
    assert!(x.open_chosen(&host(&OnceStarter::unavailable())));
    x.follow_overlay();
    assert_eq!((row(&x).len(), x.surfaces.active_id()), (2, 1));
    assert!(x.surfaces.message.is_some());
}

#[test]
fn a_computer_without_a_user_asks_for_one_first() {
    let mut x = opened();
    find(&mut x, [Found::Hosts(vec![host_named("box", None, 2222)])]);
    click(&mut x, "box,");
    assert!(chosen(&x).is_none() && x.surfaces.message.take().is_some());
    assert_eq!(focus(&x).as_deref(), Some("part0"));
    write(&mut x, "eve");
    assert!(key(&mut x, "Enter"));
    assert_eq!(chosen(&x), Some("ssh://eve@box:2222"));
}

#[test]
fn what_is_found_later_comes_behind_and_moves_nothing_under_the_pointer() {
    let mut x = opened_with(|shell| {
        profile(shell, "new work shell://");
    });
    find(&mut x, many(&["mid"]));
    assert_eq!(cards(&x), ["default", "work", "mid"]);
    x.widget_pointer.point = Some(place(&x, "mid,"));
    // Before the others by its kind, but it came later.
    find(&mut x, many(&["early", "mid"]));
    assert_eq!(cards(&x), ["default", "work", "mid", "early"]);
    // What stands under the cards would go down, so it waits while the pointer is on it.
    x.widget_pointer.point = Some(place(&x, "Always open"));
    let under = x.under_pointer();
    assert_eq!(under.as_deref(), Some("always"));
    let more = ["early", "mid", "c", "d", "e", "f"];
    find(&mut x, many(&more));
    assert_eq!((cards(&x).len(), x.under_pointer()), (4, under));
    // What a person does is shown at once, and what waited comes when the pointer goes.
    x.widget_pointer.point = Some((2., f64::from(SIZE.1) - 60.));
    x.follow_overlay();
    assert_eq!(cards(&x).len(), 8);
    // Nor does a card go from under a button that is held.
    x.html.mouse = x
        .html_at(place(&x, "mid,"))
        .map(|at| (MouseButton::Left, at));
    assert!(x.html.mouse.is_some());
    find(&mut x, many(&["mid"]));
    assert_eq!(cards(&x).len(), 8);
    x.html.mouse = None;
    x.follow_overlay();
    assert_eq!(cards(&x), ["default", "work", "mid"]);
}

/// The two last sessions turn out to be one place, so the cards behind them move up.
#[test]
fn a_card_that_goes_takes_neither_the_pointer_nor_the_focus_to_another_place() {
    let two = |shell: &mut Shell| {
        shell.restore_recents(Some("on a:ssh://ada@ten.test a:ssh://ada@box"));
        profile(shell, "new work shell://");
    };
    let one = || {
        let mut host = host_named("box", Some("ada"), 22);
        host.host_name = "ten.test".into();
        [Found::Hosts(vec![host])]
    };
    let mut x = opened_with(two);
    assert_eq!(cards(&x), ["ten.test", "box", "default", "work"]);
    x.widget_pointer.point = Some(place(&x, "default,"));
    find(&mut x, one());
    assert_eq!(
        cards(&x).len(),
        4,
        "not while the pointer is on one of them"
    );
    x.widget_pointer.point = None;
    x.focus_picker("card2");
    x.follow_overlay();
    assert_eq!(cards(&x), ["box", "default", "work"]);
    assert!(key(&mut x, "Enter"));
    assert_eq!(chosen(&x), Some("default"));
    // The place at which Tab stops goes with it, too.
    assert_eq!(picker(&x).card, 1);
}

#[test]
fn what_is_found_leaves_the_caret_and_all_that_was_typed() {
    let mut x = opened();
    write(&mut x, "adbox");
    for _ in 0..3 {
        assert!(key(&mut x, "ArrowLeft"));
    }
    find(&mut x, many(&["alpha"]));
    write(&mut x, "a@");
    assert_eq!(field(&x, "line"), "ada@box");
    // However long it is.
    let long = format!("a.test/{}", "x".repeat(3000));
    x.press_picker("tile:site");
    x.html_send(Command::Engine(Input::Text(long.clone())));
    x.follow_overlay();
    assert!(key(&mut x, "Escape"));
    x.press_picker("tile:site");
    assert_eq!(field(&x, "part0"), long);
    x.press_picker("go");
    assert_eq!(take_chosen(&mut x), Some(format!("https://{long}")));
}

#[test]
fn what_another_window_took_off_the_page_stays_off() {
    let mut x = opened();
    let kept = |x: &Xiu<()>| x.store.load_recent().unwrap().unwrap();
    x.store.save_recent("on p:work -p:play").unwrap();
    x.press_picker("clear");
    assert_eq!(kept(&x), "on -p:play");
    // The command and the settings change the list without a look at what is kept.
    x.store.save_recent("on p:work -p:new").unwrap();
    x.shell.as_mut().unwrap().keep_recents(false);
    x.keep_row();
    assert_eq!(kept(&x), "off -p:new");
    x.store.save_recent("on p:work -p:new").unwrap();
    x.press_picker("back");
    assert_eq!(kept(&x), "on p:work");
}

#[test]
fn a_single_place_can_be_changed_without_the_mouse() {
    let mut x = opened();
    find(&mut x, many(&["alpha"]));
    x.press_picker("tile:ssh");
    assert!(key(&mut x, "ArrowRight"));
    assert_eq!(focus(&x).as_deref(), Some("edit1"));
    assert!(key(&mut x, "ArrowLeft"));
    assert_eq!(focus(&x).as_deref(), Some("place1"));
    assert!(key(&mut x, "ArrowRight") && key(&mut x, "Enter"));
    assert_eq!(focus(&x).as_deref(), Some("part0"));
    assert_eq!(field(&x, "whole"), "ssh://ada@alpha");
    assert!(chosen(&x).is_none());
}

#[test]
fn a_page_that_is_not_opened_after_all_leaves_no_tab_beside() {
    let tmp = Folder::new();
    let path = tmp.page("<title>One</title><p>First</p>");
    for yes in [false, true] {
        let mut x = opened();
        let page = Recent::Page(path.to_string_lossy().into_owned());
        x.shell.as_mut().unwrap().opened_by_hand(page);
        x.new_tab(true, &host(&OnceStarter::unavailable()));
        x.follow_overlay();
        x.press_card(0, true);
        assert!(x.open_chosen(&host(&OnceStarter::unavailable())));
        assert_eq!(row(&x).len(), 3);
        let answer = if yes {
            menu::Action::OpenLink
        } else {
            menu::Action::Cancel
        };
        assert!(x.html_answer(MenuOutcome::Activate(answer)));
        finish(&mut x);
        assert_eq!(row(&x).len(), if yes { 3 } else { 2 });
    }
}

#[test]
fn a_folder_that_is_called_as_a_page_is_a_folder_and_telnet_needs_its_address() {
    let mut x = opened_with(|shell| {
        shell.opened_by_hand(Recent::Address("telnet://box".into()));
    });
    write(&mut x, "box");
    assert!(key(&mut x, "Enter"));
    assert_eq!(take_chosen(&mut x).as_deref(), Some("box"));
    let (starter, _ports) = stand_in(Kind::Linux, std::io::sink());
    x.open_text(&format!("Folder: {HOME}/a.html"), &host(&starter));
    assert!(x.surfaces.menu.is_none());
    assert_eq!(starter.calls(), 1);
    let kept = x.store.load_recent().unwrap().unwrap();
    assert!(kept.contains(" d:"), "{kept}");
}

#[test]
fn the_arrows_go_through_a_group_and_tab_from_one_to_the_next() {
    let mut x = opened();
    find(&mut x, many(&["a", "b", "c", "d", "e"]));
    let on = |x: &Xiu<()>| focus(x).unwrap_or_default();
    for expected in ["open", "tile-shell"] {
        assert!(key(&mut x, "Tab"));
        assert_eq!(on(&x), expected);
    }
    for (name, expected) in [
        ("ArrowRight", "tile-ssh"),
        ("End", "tile-file"),
        ("ArrowRight", "tile-file"),
        ("ArrowLeft", "tile-site"),
        ("Tab", "card0"),
        // Three in a row, and six of them.
        ("ArrowDown", "card3"),
        ("ArrowRight", "card4"),
        ("ArrowUp", "card1"),
        ("ArrowUp", "card1"),
        ("Tab", "always"),
    ] {
        assert!(key(&mut x, name));
        assert_eq!(on(&x), expected, "{name}");
    }
    let mut back = stroke("Tab", "Tab");
    back.mods = ModifiersState::SHIFT;
    for expected in ["card1", "tile-site"] {
        x.route_stroke(&back, false, false);
        assert_eq!(on(&x), expected, "where one was");
    }
    // Letters go to the line from there, digits, too.
    write(&mut x, "a1");
    assert_eq!(
        (on(&x).as_str(), field(&x, "line").as_str()),
        ("line", "a1")
    );
    assert!(chosen(&x).is_none());
}

#[test]
fn tile_rows_share_the_space_without_stretching_or_reordering_the_buttons() {
    const fn tile(id: &'static str) -> KindRow {
        KindRow {
            id,
            name: id,
            ..KINDS[0]
        }
    }
    static TILES: [KindRow; 12] = [
        tile("a"),
        tile("b"),
        tile("c"),
        tile("d"),
        tile("e"),
        tile("f"),
        tile("g"),
        tile("h"),
        tile("i"),
        tile("j"),
        tile("k"),
        tile("l"),
    ];
    let small: [&[usize]; 8] = [
        &[3, 2],
        &[3, 3],
        &[4, 3],
        &[4, 4],
        &[3, 3, 3],
        &[4, 3, 3],
        &[4, 4, 3],
        &[4, 4, 4],
    ];
    let wide: [&[usize]; 8] = [&[5], &[6], &[7], &[8], &[5, 4], &[5, 5], &[6, 5], &[6, 6]];
    let mut picker = Picker::new(Model::default());
    for count in 5..=12 {
        picker.kinds = &TILES[..count];
        let html = page(&picker, LINE_ID);
        let source = Writer::fixed()
            .write(&html, crate::page::viewport(480., 700., 1.), 1)
            .unwrap();
        let mut page = source.lock().unwrap();
        // Resize the same document. A resize alone does not rewrite the picker.
        for (size, viewport, scale) in SIZES {
            page.layout(viewport, scale).unwrap();
            let tiles: Vec<_> = page
                .ids()
                .into_iter()
                .filter(|(id, _)| group(id) == Some("tile-"))
                .collect();
            let rows = if size == "small" { small } else { wide };
            let expected = rows[count - 5];
            let width = if size == "small" { 92. } else { 104. };
            let counts: Vec<_> = tiles
                .chunk_by(|a, b| a.1.y == b.1.y)
                .map(|row| {
                    let left = row[0].1.x;
                    let last = row.last().unwrap().1;
                    assert!(
                        (left + last.x + last.width - viewport[0]).abs() < 1.,
                        "{size} {count}: {row:?}"
                    );
                    row.len()
                })
                .collect();
            assert_eq!(counts, expected, "{size} {count}");
            for ((id, rect), kind) in tiles.iter().zip(picker.kinds) {
                assert_eq!(*id, format!("tile-{}", kind.id));
                assert_eq!(rect.width, width, "{size} {count}");
            }
        }
    }
}

#[test]
fn the_wider_tiles_at_the_breakpoint_can_need_an_extra_row_again() {
    let x = opened();
    let mut page = x.html.source.as_ref().unwrap().lock().unwrap();
    for (width, expected) in [
        (240., &[2, 2, 2, 2, 2][..]),
        (323., &[2, 2, 2, 2, 2]),
        (324., &[3, 3, 2, 2]),
        (423., &[3, 3, 2, 2]),
        (424., &[4, 3, 3]),
        (523., &[4, 3, 3]),
        (524., &[5, 5]),
        (560., &[5, 5]),
        (560.5, &[4, 3, 3]),
        (599., &[4, 3, 3]),
        (600., &[5, 5]),
        (860., &[5, 5]),
        (861., &[5, 5]),
    ] {
        page.layout([width, 700.], 1.).unwrap();
        let tiles: Vec<_> = page
            .ids()
            .into_iter()
            .filter(|(id, _)| group(id) == Some("tile-"))
            .collect();
        let counts: Vec<_> = tiles
            .chunk_by(|a, b| a.1.y == b.1.y)
            .map(<[_]>::len)
            .collect();
        assert_eq!(counts, expected, "{width}");
    }
}

#[test]
fn on_two_tile_rows_arrows_reach_the_nearest_tile_and_a_reader_gets_each_once() {
    let mut x = opened();
    x.surfaces.access.connect();
    show(&mut x);
    let now = tree(&x);
    let expected: Vec<_> = picker(&x).kinds().map(|k| k.name).collect();
    let read: Vec<_> = now
        .nodes
        .iter()
        .map(|n| n.name.as_str())
        .filter(|n| expected.contains(n))
        .collect();
    assert_eq!(read, expected);
    // Page or file wraps, but the other tiles in its row keep their own height.
    let ids = x.html.source.as_ref().unwrap().lock().unwrap().ids();
    let height = |tile: &str| ids.iter().find(|(id, _)| id == tile).unwrap().1.height;
    assert_eq!(height("tile-shell"), height("tile-sshfs"));
    assert_eq!(height("tile-smb"), height("tile-file"));
    // Five above five: with ten tiles no window is so narrow that the rows are uneven.
    let tops: Vec<_> = ids
        .iter()
        .filter(|(id, _)| group(id) == Some("tile-"))
        .map(|(_, r)| r.y)
        .collect();
    let rows: Vec<_> = tops.chunk_by(|a, b| a == b).map(<[_]>::len).collect();
    assert_eq!(rows, [5, 5]);
    for step in [
        ("Tab", "open"),
        ("Tab", "tile-shell"),
        ("ArrowDown", "tile-sshfs"),
        ("ArrowUp", "tile-shell"),
        ("ArrowRight", "tile-ssh"),
        ("ArrowDown", "tile-ftp"),
        ("ArrowRight", "tile-smb"),
        ("ArrowUp", "tile-telnet"),
        ("ArrowRight", "tile-files"),
        ("ArrowRight", "tile-sftp"),
        ("ArrowDown", "tile-file"),
        ("ArrowLeft", "tile-site"),
        ("Tab", "card0"),
    ]
    .into_iter()
    .enumerate()
    {
        let (at, (name, expected)) = step;
        assert!(key(&mut x, name));
        assert_eq!(focus(&x).as_deref(), Some(expected), "{at} {name}");
    }
}

#[test]
fn it_has_three_two_or_one_in_a_row_and_is_never_too_wide() {
    for (width, columns) in [(1200., 3), (861., 3), (800., 2), (480., 1), (240., 1)] {
        let mut picker = example(false, false);
        for over in [false, true] {
            if over {
                picker.pop = Some(Pop {
                    kind: 1,
                    fields: Fields::new(&KINDS[1]),
                    secret: Secret::default(),
                    place: 0,
                    all: false,
                    top: 0.,
                    aside: false,
                    from: String::new(),
                });
            }
            let html = page(&picker, "line");
            let first = crate::page::viewport(width, 300., 1.);
            let source = Writer::fixed().write(&html, first, 1).unwrap();
            let mut page = source.lock().unwrap();
            page.layout([width, 300.], 1.).unwrap();
            let [wide, high] = page.document_size();
            assert!(wide <= width, "{width}: {wide}");
            let ids = page.ids();
            // All of it can be scrolled to.
            assert!(ids.iter().all(|(_, r)| r.y + r.height <= high), "{width}");
            let cards = || ids.iter().filter(|(id, _)| group(id) == Some("card"));
            let top = cards().next().unwrap().1.y;
            assert_eq!(cards().filter(|(_, r)| r.y == top).count(), columns);
        }
    }
}

#[test]
fn the_page_is_there_at_once_and_the_places_come_when_they_are_found() {
    let tmp = Folder::new();
    let ssh = tmp.page("").parent().unwrap().join("ssh");
    std::fs::create_dir(&ssh).unwrap();
    std::fs::write(ssh.join("config"), "Host alpha\n User eve\n").unwrap();
    let mut x = empty_ui(WakeSender::new((), |_, _| true));
    x.html.writer = Writer::fixed();
    x.pointer.set_size(SIZE);
    x.shell.as_mut().unwrap().set_overlay(false);
    let (release, silent) = std::sync::mpsc::channel::<()>();
    let silent = std::sync::Mutex::new(silent);
    let list = || {
        let [Found::Drives(list), _] = drive(ROOT_DRIVE, "", None) else {
            panic!()
        };
        list
    };
    // The drive does not answer.
    let ask = move |_: &str| {
        let _ = silent.lock().unwrap().recv();
        None
    };
    x.html.look_in(Sources::new(
        Some(ssh),
        Some(HOME.into()),
        "ada",
        std::sync::Arc::new(list),
        std::sync::Arc::new(ask),
    ));
    x.start_text();
    x.sync_surfaces();
    assert!(x.html_visible() && focus(&x).as_deref() == Some("line"));
    let limit = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while cards(&x).len() < 4 {
        assert!(std::time::Instant::now() < limit, "{:?}", cards(&x));
        std::thread::sleep(std::time::Duration::from_millis(1));
        x.follow_overlay();
    }
    let mut found = cards(&x);
    found.sort();
    let root = format!("Drive {}", ROOT_DRIVE.trim_end_matches('\\'));
    assert_eq!(found, [&root, "Home folder", "alpha", "default"]);
    drop(release);
}

/// The rows of the menu that is open.
fn rows_of_menu(x: &Xiu<()>) -> Vec<&'static str> {
    let menu = x.surfaces.menu.as_ref().unwrap();
    menu.items.iter().map(|item| item.id).collect()
}

fn answer_place(x: &mut Xiu<()>, what: OnPlace) {
    let menu = menu::Action::Place(what);
    assert!(x.html_answer(MenuOutcome::Activate(menu)));
    x.follow_overlay();
}

fn card_named(x: &Xiu<()>, name: &str) -> usize {
    let mut cards = picker(x).model.cards.iter();
    cards.position(|card| card.name == name).unwrap()
}

fn file_session(tmp: &Folder, kind: FileKind) -> (String, String) {
    // A suffix alone cannot distinguish a directory from a page.
    let dir = tmp.0.join("work.html");
    std::fs::create_dir(&dir).unwrap();
    let path = match kind {
        FileKind::Folder => dir,
        FileKind::Page => dir.join("notes.HTM"),
        FileKind::Other => dir.join("draft copy.txt"),
    };
    if kind != FileKind::Folder {
        std::fs::write(&path, "<title>Draft</title>").unwrap();
    }
    let url = kinds::folder_address(path.to_str().unwrap());
    let mut x = opened();
    let none = OnceStarter::unavailable();
    if kind == FileKind::Other {
        x.tab_request(TabRequest::Open(url.clone()), true, &host(&none));
    } else {
        x.open_text(&url, &host(&none));
    }
    if kind == FileKind::Page {
        assert!(x.file_question());
        assert!(x.shell.as_ref().unwrap().recents().list().is_empty());
        assert!(x.html_answer(MenuOutcome::Activate(menu::Action::OpenLink)));
        finish(&mut x);
    }
    assert_eq!(none.calls(), 0);
    let kept = x.store.load_recent().unwrap().unwrap();
    let read = Recents::from_words(&kept);
    assert_eq!(read.list(), [Recent::File(url.clone(), kind)]);
    (url, kept)
}

#[test]
fn a_file_card_and_its_menu_reopen_what_was_found_and_select_only_the_named_file() {
    let none = OnceStarter::unavailable();
    for kind in [FileKind::Folder, FileKind::Page, FileKind::Other] {
        let tmp = Folder::new();
        let (url, kept) = file_session(&tmp, kind);
        let path = kinds::folder_path(&url);
        let (title, label) = match kind {
            FileKind::Folder => ("work.html", "Files"),
            FileKind::Page => ("notes.HTM", "Page or file"),
            FileKind::Other => ("draft copy.txt", "Files"),
        };
        let name = format!("{title}, {label} \u{b7} {path}");
        for how in [None, Some(OnPlace::Open), Some(OnPlace::Aside)] {
            let mut x = opened_with(|s| s.restore_recents(Some(&kept)));
            assert_eq!(cards(&x), [title, "default"]);
            assert!(names(&x).contains(&name), "{name}");
            let aside = how == Some(OnPlace::Aside);
            if let Some(action) = how {
                x.open_place_menu(0, None);
                answer_place(&mut x, action);
            } else {
                click(&mut x, &name);
            }
            assert_eq!(chosen(&x), Some(url.as_str()));
            assert!(x.open_chosen(&host(&none)));
            if kind == FileKind::Page {
                assert!(x.file_question());
                assert!(x.html_answer(MenuOutcome::Activate(menu::Action::OpenLink)));
                finish(&mut x);
                assert_eq!(x.front_title(), "notes.HTM   Draft");
            } else {
                x.sync_surfaces();
                assert!(x.folder_tab().is_some());
                assert_eq!(x.front_title(), "work.html");
                if kind == FileKind::Other {
                    let limit = std::time::Instant::now() + std::time::Duration::from_secs(10);
                    while !names(&x)
                        .iter()
                        .any(|n| n.starts_with(title) && n.contains(", chosen,"))
                    {
                        assert!(std::time::Instant::now() < limit, "{:?}", names(&x));
                        x.poll_folders(0, &mut None);
                        std::thread::sleep(std::time::Duration::from_millis(1));
                    }
                }
            }
            assert_eq!(row(&x).len(), if aside { 2 } else { 1 });
            assert!(x.viewer_actions.is_empty() && x.opened_files.is_empty());
        }
        let mut x = opened_with(|s| s.restore_recents(Some(&kept)));
        x.open_place_menu(0, None);
        if kind == FileKind::Page {
            assert_eq!(rows_of_menu(&x), ["place.open", "place.aside", "place.off"]);
        } else {
            assert_eq!(
                rows_of_menu(&x),
                [
                    "place.open",
                    "place.aside",
                    "place.shell",
                    "place.change",
                    "place.off"
                ]
            );
            answer_place(&mut x, OnPlace::Shell);
            let dir = tmp.0.join("work.html");
            let words = take_chosen(&mut x).unwrap();
            assert_eq!(
                std::path::Path::new(words.strip_prefix(FOLDER).unwrap()),
                dir
            );
            x.open_place_menu(0, None);
            answer_place(&mut x, OnPlace::Change);
            assert_eq!(field(&x, "part0"), path);
        }
    }
    assert_eq!(none.calls(), 0);
}

#[test]
fn a_gone_file_target_keeps_its_card_and_explains_the_refusal_in_the_picker() {
    let none = OnceStarter::unavailable();
    for kind in [FileKind::Folder, FileKind::Page, FileKind::Other] {
        let tmp = Folder::new();
        let (url, kept) = file_session(&tmp, kind);
        std::fs::rename(kinds::folder_path(&url), tmp.0.join("moved")).unwrap();
        let mut x = opened_with(|s| s.restore_recents(Some(&kept)));
        let card = picker(&x).model.cards[0].clone();
        assert_eq!(
            card.kind,
            if kind == FileKind::Page {
                "file"
            } else {
                "files"
            }
        );
        for aside in [false, true] {
            x.press_card(0, aside);
            assert!(x.open_chosen(&host(&none)));
            x.follow_overlay();
            assert_eq!(
                x.surfaces.message.as_deref(),
                Some("That file or folder is no longer there.")
            );
            assert_eq!(x.surfaces.picker(), Some(1));
            assert_eq!(row(&x).len(), 1);
            assert_eq!(picker(&x).model.cards[0], card);
            assert_eq!(x.shell.as_ref().unwrap().recents().words(), kept);
            assert!(x.surfaces.menu.is_none() && x.viewer_actions.is_empty());
        }
    }
}

#[test]
fn an_older_file_address_stays_in_files_until_the_page_really_opens() {
    let tmp = Folder::new();
    let url = kinds::folder_address(tmp.page("<title>Here</title>").to_str().unwrap());
    let mut old = Recents::default();
    old.add(Recent::Address(url.clone()));
    let mut x = opened_with(|s| s.restore_recents(Some(&old.words())));
    let none = OnceStarter::unavailable();
    for action in [menu::Action::Cancel, menu::Action::OpenLink] {
        assert_eq!(picker(&x).model.cards[0].kind, "files");
        click(&mut x, "index.html, Files");
        x.open_chosen(&host(&none));
        assert!(x.file_question());
        assert_eq!(x.shell.as_ref().unwrap().recents(), &old);
        x.html_answer(MenuOutcome::Activate(action));
        finish(&mut x);
    }
    x.new_tab(true, &host(&none));
    x.follow_overlay();
    assert_eq!(cards(&x), ["index.html", "default"]);
    assert_eq!(picker(&x).model.cards[0].kind, "file");
    assert_eq!(
        x.shell.as_ref().unwrap().recents().list(),
        [Recent::File(url, FileKind::Page)]
    );
}

#[test]
fn the_card_of_a_folder_opens_it_in_the_tab_and_its_menu_starts_the_shell_there() {
    let tmp = Folder::new();
    // As the system writes it. The folder of the tests may be named with both kinds of stroke.
    let home = tmp.0.to_string_lossy().into_owned();
    let home = home.replace('/', std::path::MAIN_SEPARATOR_STR);
    let none = OnceStarter::unavailable();
    let mut x = opened();
    find(&mut x, [Found::Home(home.clone())]);
    assert_eq!(cards(&x), ["default", "Home folder"]);
    click(&mut x, "Home folder,");
    let address = chosen(&x).unwrap().to_owned();
    assert!(address.starts_with("file://"), "{address}");
    assert!(x.open_chosen(&host(&none)));
    // The same tab is the folder now, and nothing was started for it.
    assert_eq!(x.surfaces.tabs.summaries()[0].state, "folder");
    assert_eq!((row(&x).len(), x.folder_tab()), (1, Some(1)));
    // It is the last session, and the same card as before.
    x.new_tab(true, &host(&none));
    x.follow_overlay();
    assert_eq!(cards(&x), ["Home folder", "default"]);
    // Its menu has the shell, which the card itself was before.
    x.open_place_menu(0, None);
    let rows = [
        "place.open",
        "place.aside",
        "place.shell",
        "place.change",
        "place.off",
    ];
    assert_eq!(rows_of_menu(&x), rows);
    answer_place(&mut x, OnPlace::Shell);
    assert_eq!(chosen(&x), Some(format!("Folder: {home}").as_str()));
    let (starter, _ports) = stand_in(Kind::Linux, std::io::sink());
    assert!(x.open_chosen(&host(&starter)));
    assert_eq!(starter.calls(), 1);
    assert!(x.shown() && x.folder_tab().is_none());
    // The shell of a file's card starts in the folder of the file.
    let file = tmp.page("<p>a</p>");
    let above = file.parent().unwrap().to_string_lossy().into_owned();
    assert_eq!(shell_folder(file.to_string_lossy().into_owned()), above);
    assert_eq!(shell_folder(above.clone()), above);
}

#[test]
fn a_folder_that_no_address_can_name_still_has_the_shell() {
    let odd = if cfg!(windows) { r"C:\a%b" } else { "/a%b" };
    let mut x = opened();
    find(&mut x, [Found::Home(odd.into())]);
    let at = card_named(&x, "Home folder");
    let card = &picker(&x).model.cards[at];
    assert_eq!(card.words, format!("Folder: {odd}"));
    assert!(
        card.detail.ends_with(&format!("shell in {odd}")),
        "{card:?}"
    );
    // The card is the shell already.
    x.open_place_menu(at, None);
    let rows = ["place.open", "place.aside", "place.change", "place.off"];
    assert_eq!(rows_of_menu(&x), rows);
    assert!(x.html_answer(MenuOutcome::Back));
    // So is what is typed.
    x.press_picker("tile:files");
    x.focus_picker("whole");
    x.html_send(Command::Engine(Input::Text(odd.into())));
    x.follow_overlay();
    assert_eq!(field(&x, "part0"), odd);
    x.press_picker("go");
    assert_eq!(take_chosen(&mut x), Some(format!("Folder: {odd}")));
}

#[test]
fn a_folder_is_named_by_its_path_by_its_address_or_as_the_line_names_its_shell() {
    let (path, address) = if cfg!(windows) {
        (r"C:\a b", "file:///C:/a b")
    } else {
        ("/a b", "file:///a b")
    };
    for typed in [
        path.to_owned(),
        address.to_owned(),
        format!("Folder: {path}"),
        format!(" \"{path}\""),
    ] {
        assert_eq!(
            kinds::folder_words(&typed).as_deref(),
            Ok(address),
            "{typed}"
        );
    }
    assert_eq!(kinds::folder_path(&format!("Folder: {path}")), path);
    assert_eq!(kinds::folder_path(address), path);
    // The address of another kind is no reason to forget the path that was typed.
    let files = &KINDS[kinds::place(&KINDS, "files").unwrap()];
    assert_eq!((files.read)("sftp://ada@a.test"), None);
    assert_eq!((files.read)(address), Some(vec![path.to_owned()]));
    if cfg!(windows) {
        for (typed, opens) in [
            ("ntfs://C/a b", address),
            ("ntfs://", "file://"),
            ("D:", "file:///D:/"),
        ] {
            assert_eq!(kinds::folder_words(typed).as_deref(), Ok(opens), "{typed}");
        }
    }
    for no in [
        "notes",
        "file://notes",
        "sftp://ada@a.test",
        "Folder: notes",
    ] {
        assert!(kinds::folder_words(no).is_err(), "{no}");
    }
    // A last session with half a path is a card that opens what the session was.
    let x = opened_with(|shell| shell.restore_recents(Some("on a:file://notes")));
    assert_eq!(picker(&x).model.cards[0].words, "file://notes");
}

#[test]
fn a_computer_of_ssh_has_its_folders_in_the_pop_ups_and_in_its_menu() {
    let mut x = opened();
    let hosts = vec![
        host_named("beta", Some("ada"), 2222),
        host_named("box", None, 22),
    ];
    find(&mut x, [Found::Hosts(hosts)]);
    let places = |x: &Xiu<()>| {
        let page = x.html.source.as_ref().unwrap().lock().unwrap();
        let ids = page.ids().into_iter();
        ids.filter(|(id, _)| group(id) == Some("place")).count()
    };
    for kind in ["sftp", "sshfs"] {
        // The pop-up says what opens, and one click opens it.
        x.press_picker(&format!("tile:{kind}"));
        assert_eq!(places(&x), 2);
        let address = format!("{kind}://ada@beta:2222");
        let said = format!("beta, {address}");
        assert!(names(&x).contains(&said), "{:?}", names(&x));
        click(&mut x, &said);
        assert_eq!(take_chosen(&mut x), Some(address));
        // Without a user it asks for one first.
        click(&mut x, &format!("box, {kind}://box"));
        assert!(chosen(&x).is_none() && x.surfaces.message.take().is_some());
        assert_eq!(field(&x, "whole"), format!("{kind}://box"));
        assert_eq!(focus(&x).as_deref(), Some("part0"));
        write(&mut x, "eve");
        assert!(key(&mut x, "Enter"));
        assert_eq!(take_chosen(&mut x), Some(format!("{kind}://eve@box")));
        assert!(key(&mut x, "Escape"));
    }
    // What was set up for SSH is offered for nothing that is not secret.
    for kind in ["ftp", "telnet"] {
        x.press_picker(&format!("tile:{kind}"));
        assert_eq!(places(&x), 0, "{kind}");
        assert!(key(&mut x, "Escape"));
    }
    // The card itself is the session, and its menu leads to the files.
    click(&mut x, "beta, SSH");
    assert_eq!(take_chosen(&mut x).as_deref(), Some("ssh://ada@beta:2222"));
    x.open_place_menu(card_named(&x, "beta"), None);
    answer_place(&mut x, OnPlace::Files);
    assert_eq!(take_chosen(&mut x).as_deref(), Some("sftp://ada@beta:2222"));
    x.open_place_menu(card_named(&x, "box"), None);
    answer_place(&mut x, OnPlace::Files);
    assert!(chosen(&x).is_none() && x.surfaces.message.take().is_some());
    assert_eq!(field(&x, "whole"), "sftp://box");
    assert!(key(&mut x, "Escape"));
    // A shell of this computer has neither row.
    x.open_place_menu(card_named(&x, "default"), None);
    let rows = ["place.open", "place.aside", "place.change", "place.off"];
    assert_eq!(rows_of_menu(&x), rows);
}

#[test]
fn the_folders_of_another_computer_are_cards_that_say_where_they_lead() {
    let mut x = opened_with(|shell| {
        shell.restore_recents(Some(
            "on a:sftp://ada@box.test:2200/srv/a a:ftp://files.test/pub a:file://",
        ));
    });
    assert_eq!(
        cards(&x),
        ["box.test", "files.test", "This computer", "default"]
    );
    // The folder at the top is another place than all of the computer.
    let top = Recent::Folder(std::path::MAIN_SEPARATOR_STR.into());
    x.shell.as_mut().unwrap().opened_by_hand(top);
    x.follow_overlay();
    assert_eq!(cards(&x).len(), 5);
    assert!(cards(&x).contains(&"This computer".to_owned()));
    let page = page(picker(&x), "line");
    for said in [
        "SFTP \u{b7} ada@box.test:2200/srv/a<",
        "FTP \u{b7} files.test/pub<",
        "Files \u{b7} drives and folders<",
    ] {
        assert!(page.contains(said), "{said}");
    }
    click(&mut x, "box.test,");
    assert_eq!(
        take_chosen(&mut x).as_deref(),
        Some("sftp://ada@box.test:2200/srv/a")
    );
    click(&mut x, "This computer,");
    assert_eq!(take_chosen(&mut x).as_deref(), Some("file://"));
    // Nobody gets what is not secret by a name alone.
    write(&mut x, "files.test");
    assert!(key(&mut x, "Enter"));
    assert_eq!(take_chosen(&mut x).as_deref(), Some("files.test"));
    // Each is a place of its pop-up, to be changed there.
    x.press_picker("tile:sftp");
    click(&mut x, "Change box.test");
    assert_eq!(
        [0, 1, 2, 3].map(|at| field(&x, &format!("part{at}"))),
        ["ada", "box.test", "2200", "/srv/a"]
    );
}

#[test]
fn letters_of_a_name() {
    for (name, two) in [
        ("build-01", "B0"),
        ("My Linux", "ML"),
        ("ß", "SS"),
        ("·", ""),
    ] {
        assert_eq!(letters(name), two);
    }
}

#[test]
#[ignore = "manual headless first-frame timing"]
fn first_page_frame() {
    use xiu_core::{controls::Chrome, shell::View};
    use xiu_render::snapshot::{Bench, snapshot};
    let new_tab = page(&example(true, false), "line");
    let gradients = "<!doctype html><style>div{width:200px;height:200px;background:radial-gradient(red,blue)}.c{background:conic-gradient(red,blue,red)}</style><div></div><div class=c></div><div></div>";
    for round in 0..6 {
        for scale in [1., 1.25] {
            for (name, html) in [("tab", new_tab.as_str()), ("gradients", gradients)] {
                let start = std::time::Instant::now();
                let source = crate::page::own::first_page(html, scale);
                let first = snapshot(
                    crate::schemes::compiled(),
                    || None,
                    &xiu_core::backend::attempt_order(None),
                    SIZE,
                    scale.into(),
                    0.,
                    Box::new(xiu_render::fonts::system_glyphs(scale.into())),
                    |_, _, _| {
                        (
                            View {
                                rows: vec![],
                                cursor: None,
                                underlines: vec![],
                            },
                            false,
                            Chrome::at_start(false),
                        )
                    },
                    None::<(Bench, fn(usize, (usize, usize)) -> View)>,
                    Some((source, 0.)),
                )
                .unwrap();
                let elapsed = start.elapsed();
                eprintln!("{round} {name} {scale} {elapsed:?} {}", first.adapter);
            }
        }
    }
}
