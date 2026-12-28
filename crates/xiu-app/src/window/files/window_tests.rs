use super::fake::Tree;
use super::*;
use crate::page::tests::Folder;
use crate::tab::tests::OnceStarter;
use crate::window::tests::{empty_ui, stroke};
use tabs::Launchers;
use winit::event::{DeviceId, ElementState};

const SIZE: (u32, u32) = (1000, 700);

fn opened() -> Xiu<()> {
    let mut x = empty_ui(WakeSender::new((), |_, _| true));
    x.html.fix_for_tests();
    x.pointer.set_size(SIZE);
    let shell = x.shell.as_mut().unwrap();
    shell.set_overlay(false);
    shell.set_offers(vec![]);
    let _ = shell.take_profile_change();
    x.start_text();
    x.sync_surfaces();
    x
}

fn host(starter: &dyn Starter) -> Launchers<'_> {
    Launchers {
        shell: starter,
        wsl: starter,
        ssh: starter,
        telnet: starter,
    }
}

fn key(x: &mut Xiu<()>, name: &str, mods: ModifiersState) -> TabKey {
    let code = match name.chars().next() {
        Some(c) if name.len() == 1 && c.is_ascii_digit() => format!("Digit{c}"),
        Some(c) if name.len() == 1 && c.is_ascii_alphabetic() => {
            format!("Key{}", c.to_ascii_uppercase())
        }
        _ => name.into(),
    };
    let mut k = stroke(&code, name);
    k.mods = mods;
    if name.chars().count() == 1 && mods.is_empty() {
        k.text = Some(name.into());
    }
    let route = x.route_stroke(&k, false, false);
    x.follow_overlay();
    x.sync_surfaces();
    route
}

fn until(x: &mut Xiu<()>, done: impl Fn(&Xiu<()>) -> bool) {
    let limit = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !done(x) {
        assert!(
            std::time::Instant::now() < limit,
            "it did not come: {:?}",
            names(x)
        );
        std::thread::sleep(std::time::Duration::from_millis(1));
        x.poll_folders(0, &mut None);
        x.sync_surfaces();
    }
}

fn names(x: &Xiu<()>) -> Vec<String> {
    let Some(source) = &x.html.source else {
        return Vec::new();
    };
    let page = source.lock().unwrap();
    page.regions().iter().map(|r| r.name.clone()).collect()
}

fn seen(x: &Xiu<()>, start: &str) -> bool {
    names(x).iter().any(|n| n.starts_with(start))
}

fn place(x: &Xiu<()>, name: &str) -> (f64, f64) {
    let mut page = x.html.source.as_ref().unwrap().lock().unwrap();
    let (top, bottom) = x.page_room();
    page.layout([SIZE.0 as f32, (SIZE.1 - top - bottom) as f32], 1.)
        .unwrap();
    let region = page.regions().iter().find(|r| r.name.starts_with(name));
    let b = region.unwrap_or_else(|| panic!("{name}")).bounds;
    (
        f64::from(b.x + b.width / 2.),
        f64::from(b.y + b.height / 2.) + f64::from(top),
    )
}

fn click(x: &mut Xiu<()>, name: &str, ms: u64) {
    x.widget_pointer.point = Some(place(x, name));
    for state in [ElementState::Pressed, ElementState::Released] {
        let event = WindowEvent::MouseInput {
            device_id: DeviceId::dummy(),
            state,
            button: MouseButton::Left,
        };
        assert!(x.html_pointer(&event, ms), "{name}");
    }
    x.sync_surfaces();
}

fn folder() -> (Folder, String) {
    let folder = Folder::new();
    std::fs::create_dir(folder.0.join("inner")).unwrap();
    std::fs::write(folder.0.join("inner").join("deep.txt"), "deep").unwrap();
    std::fs::write(folder.0.join("a.txt"), "words of a").unwrap();
    std::fs::write(folder.0.join("page.html"), "<title>Its title</title>").unwrap();
    let path = folder.0.to_string_lossy().into_owned();
    (folder, path)
}

#[test]
fn a_folder_opens_in_the_tab_that_picks_it_and_a_file_is_still_shown_by_the_system() {
    let (folder, path) = folder();
    let none = OnceStarter::unavailable();
    let mut x = opened();
    x.open_text(&path, &host(&none));
    x.sync_surfaces();
    assert_eq!(x.surfaces.tabs.order.len(), 1);
    assert_eq!(x.surfaces.tabs.summaries()[0].state, "folder");
    assert!(x.html_visible() && !x.shown());
    until(&mut x, |x| seen(x, "a.txt"));
    let title = folder.0.file_name().unwrap().to_string_lossy().into_owned();
    assert_eq!(x.front_title(), title);
    assert_eq!(x.surfaces.tabs.order[0].name(), title);
    // A page has nothing to load again here, and the next new tab is a picker beside it.
    assert_eq!(x.window_menu().items, menu::window_menu().items);
    x.new_tab(true, &host(&none));
    x.sync_surfaces();
    assert!(seen(&x, "Address or name"));
    x.choose(1);
    x.sync_surfaces();
    assert!(seen(&x, "a.txt"));
    x.choose(2);
    x.open_text(&format!("{path}/a.txt"), &host(&none));
    assert_eq!(x.viewer_actions.len(), 1);
    let kept = x.shell.as_ref().unwrap().recents().list();
    assert!(matches!(
        kept,
        [
            Recent::File(_, FileKind::Other),
            Recent::File(_, FileKind::Folder)
        ]
    ));
}

#[test]
fn a_file_chosen_on_arrival_is_in_view_even_when_hidden_below_many_folders() {
    let mut x = opened();
    let folders: Vec<_> = (0..50).map(|i| format!("/folder{i}/")).collect();
    let tree = Tree::new(&folders.iter().map(String::as_str).collect::<Vec<_>>());
    tree.put("/.draft", b"");
    x.forget_tab_page(1);
    x.show_folder(1, tree.link(""), b"/".to_vec());
    let explorer = x.html.folders.tabs.get_mut(&1).unwrap();
    let path = if cfg!(windows) { "/.DRAFT" } else { "/.draft" };
    explorer.view_mut().awaited = Some(path.into());
    x.sync_surfaces();
    until(&mut x, |x| seen(x, ".draft,"));
    let view = x.html.folders.tabs.get(&1).unwrap().view();
    assert_eq!(view.at_cursor().unwrap().name(), b".draft");
    assert_eq!(view.picked().len(), 1);
}

#[test]
fn a_typed_match_has_the_same_focused_chosen_label_as_an_arrow_and_modifiers_cannot_type() {
    let mut x = opened();
    let tree = Tree::new(&["/alpha", "/beta", "/charlie"]);
    x.forget_tab_page(1);
    x.show_folder(1, tree.link("sftp://box.test"), b"/".to_vec());
    x.sync_surfaces();
    until(&mut x, |x| seen(x, "charlie"));
    let focused = |x: &Xiu<()>| {
        let page = x.html.source.as_ref().unwrap().lock().unwrap();
        page.regions()
            .iter()
            .find(|r| r.focused)
            .unwrap()
            .name
            .clone()
    };
    let none = ModifiersState::empty();
    key(&mut x, "Home", none);
    let first = focused(&x);
    for mods in [
        ModifiersState::CONTROL,
        ModifiersState::ALT,
        ModifiersState::SUPER,
    ] {
        let mut k = stroke("KeyB", "b");
        k.text = Some("b".into());
        k.mods = mods;
        x.route_stroke(&k, false, false);
        x.sync_surfaces();
        assert_eq!(focused(&x), first, "{mods:?}");
    }
    key(&mut x, "ArrowDown", none);
    let arrow = focused(&x);
    assert!(arrow.starts_with("beta,") && arrow.contains("chosen"));
    key(&mut x, "Home", none);
    assert_eq!(key(&mut x, "b", none), TabKey::Consumed);
    assert_eq!(focused(&x), arrow);
    key(&mut x, "ContextMenu", none);
    key(&mut x, "Escape", none);
    key(&mut x, "c", none);
    assert!(focused(&x).starts_with("charlie,"));
}

#[test]
fn keyboard_wrap_reveals_the_last_ancestor_even_when_the_menu_is_taller_than_the_page() {
    let mut x = opened();
    let path: String = (1..=40).map(|n| format!("/folder{n}")).collect();
    let tree = Tree::new(&[&format!("{path}/")]);
    x.forget_tab_page(1);
    x.show_folder(1, tree.link("ftp://box.test"), path.into_bytes());
    x.sync_surfaces();
    assert!(x.press_folders("steps-menu"));
    let count = x.folder_now().unwrap().0.menu.as_ref().unwrap().items.len();
    assert!(count > 25);
    let none = ModifiersState::empty();
    for (key_name, expected) in [("ArrowUp", count), ("ArrowDown", 1)] {
        key(&mut x, key_name, none);
        let page = x.html.source.as_ref().unwrap().lock().unwrap();
        let r = page.regions().iter().find(|r| r.focused).unwrap();
        assert_eq!(r.name, format!("folder{expected}"));
        let b = page.shown(r.node, r.bounds);
        assert!(
            b.y >= 0. && b.y + b.height <= page.viewport().height,
            "{b:?}"
        );
        assert_eq!(
            page.press_at([b.x + 10., b.y + 10.]),
            Some(format!("step:0:{expected}"))
        );
    }
}

#[test]
fn clicking_a_rendered_ancestor_opens_it_on_the_same_server_and_back_returns() {
    let mut x = opened();
    let tree = Tree::new(&[
        "/Projects/",
        "/Projects/Notes/",
        "/Projects/Notes/diary.txt",
    ]);
    x.forget_tab_page(1);
    x.show_folder(1, tree.link("sftp://box.test"), b"/Projects/Notes".to_vec());
    x.sync_surfaces();
    until(&mut x, |x| seen(x, "diary.txt"));
    assert!(seen(&x, "box.test (SFTP)"));
    assert!(!seen(&x, "Notes"), "the current folder is not a button");
    click(&mut x, "Projects", 100);
    until(&mut x, |x| seen(x, "Notes, Folder"));
    assert_eq!(x.front_title(), "Projects");
    click(&mut x, "Back", 200);
    until(&mut x, |x| seen(x, "diary.txt"));
    assert_eq!(x.front_title(), "Notes");
}

#[test]
fn the_mouse_and_the_keys_work_on_the_page_as_it_is_drawn() {
    let (folder, path) = folder();
    let mut x = opened();
    x.open_text(&path, &host(&OnceStarter::unavailable()));
    x.sync_surfaces();
    until(&mut x, |x| seen(x, "a.txt"));
    let none = ModifiersState::empty();
    assert!(seen(&x, "List, chosen"));
    click(&mut x, "a.txt", 1000);
    assert!(
        names(&x)
            .iter()
            .any(|n| n.starts_with("a.txt") && n.contains("chosen"))
    );
    // A tool, too.
    click(&mut x, "Icons", 2000);
    assert!(seen(&x, "Icons, chosen"));
    // Space shows the text, and Esc ends that.
    assert_eq!(key(&mut x, " ", none), TabKey::Consumed);
    until(&mut x, |x| {
        let x = x.html.folders.tabs.values().next().unwrap();
        matches!(&x.peek, Some((_, explorer::Peek::Text(words))) if words == "words of a")
    });
    key(&mut x, "Escape", none);
    assert_eq!(x.surfaces.tabs.order.len(), 1);
    // Enter renames: the name is typed into the field.
    key(&mut x, "Enter", none);
    let page = |x: &Xiu<()>| x.html.source.clone().unwrap();
    assert_eq!(
        page(&x).lock().unwrap().focused_id().as_deref(),
        Some("name")
    );
    assert_eq!(page(&x).lock().unwrap().field("name"), "a.txt");
    key(&mut x, "Home", none);
    key(&mut x, "b", none);
    assert_eq!(page(&x).lock().unwrap().field("name"), "ba.txt");
    key(&mut x, "Enter", none);
    until(&mut x, |x| seen(x, "ba.txt"));
    assert!(folder.0.join("ba.txt").exists() && !folder.0.join("a.txt").exists());
    // Letters in the search are no commands of the list.
    key(&mut x, "f", ModifiersState::CONTROL);
    for c in ["b", "a", "."] {
        key(&mut x, c, none);
    }
    assert_eq!(page(&x).lock().unwrap().field("filter"), "ba.");
    assert!(seen(&x, "ba.txt") && !seen(&x, "inner"));
    // And a chosen folder is opened, with its name in the line above.
    key(&mut x, "Escape", none);
    click(&mut x, "inner", 9000);
    click(&mut x, "inner", 9100);
    until(&mut x, |x| seen(x, "deep.txt"));
    assert_eq!(x.front_title(), "inner");
    assert!(x.surfaces.tabs.summaries()[0].url.ends_with("inner"));
}

#[test]
fn pages_and_programs_are_opened_by_the_window_after_the_questions() {
    let (_folder, path) = folder();
    let none = OnceStarter::unavailable();
    let mut x = opened();
    x.open_text(&path, &host(&none));
    x.sync_surfaces();
    until(&mut x, |x| seen(x, "a.txt"));
    let common = x.html.folders.common.as_mut().unwrap();
    let e = x.html.folders.tabs.get_mut(&1).unwrap();
    let at = e
        .view()
        .rows()
        .iter()
        .position(|r| r.item.name() == b"page.html");
    e.view_mut().pick(at.unwrap());
    e.press("open", [0.; 2], common);
    x.sync_surfaces();
    assert!(x.open_chosen(&host(&none)));
    let limit = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while x.surfaces.tabs.order.len() < 2 {
        assert!(std::time::Instant::now() < limit);
        x.poll_html(0, &mut None);
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert_eq!(x.surfaces.tabs.summaries()[1].state, "page");
    assert!(x.opened_files.is_empty());
    // The folder is still in its own tab.
    x.choose(1);
    x.sync_surfaces();
    assert!(seen(&x, "a.txt"));
    // A terminal there is a tab that starts in the folder.
    let starter = OnceStarter::unavailable();
    click(&mut x, "More", 1);
    click(&mut x, "Open a terminal here", 2);
    x.open_chosen(&host(&starter));
    assert_eq!(starter.calls(), 1);
    assert_eq!(x.surfaces.tabs.order.len(), 3);
}

#[test]
fn what_is_dragged_over_another_tab_goes_there_after_a_moment() {
    let mut x = opened();
    let tree = Tree::new(&["/a.txt", "/f/"]);
    let other = Tree::new(&["/z/"]);
    x.forget_tab_page(1);
    x.show_folder(1, tree.link("sftp://a@one.test"), b"/".to_vec());
    let second = x.surfaces.tabs.push("", tabs::SFTP);
    x.show_folder(second, other.link("sftp://a@two.test"), b"/".to_vec());
    x.choose(1);
    x.sync_surfaces();
    until(&mut x, |x| seen(x, "a.txt"));
    let (e, common) = x.folder_now().unwrap();
    let at = e
        .view()
        .rows()
        .iter()
        .position(|r| r.item.name() == b"a.txt");
    let item = e.view().rows()[at.unwrap()].item.path.clone();
    let link = e.view().link.clone();
    e.begin_drag(link, vec![item], None, [400., 200.], 0);
    e.aim_at(
        Some(pointer::Target::Tab(second)),
        [400., 200.],
        Mods::default(),
        0,
    );
    let _ = common;
    let mut deadline = None;
    x.poll_folders(1, &mut deadline);
    assert_eq!(x.surfaces.active_id(), 1);
    x.poll_folders(deadline.unwrap(), &mut None);
    assert_eq!(x.surfaces.active_id(), second);
    until(&mut x, |x| seen(x, "z"));
    let (e, common) = x.folder_now().unwrap();
    let at = [500., 400.];
    e.pointer(
        Event::Move,
        at,
        Some("g:0:0"),
        Mods::default(),
        5000,
        common,
    );
    e.pointer(Event::Up, at, Some("g:0:0"), Mods::default(), 5000, common);
    until(&mut x, |x| seen(x, "a.txt"));
    // From one server to another it is a copy.
    assert_eq!(tree.paths(), ["/a.txt", "/f"]);
    assert_eq!(other.file("/a.txt").as_deref(), Some(&b"/a.txt"[..]));
}

/// What is typed goes where the caret is, also in the middle, and the page is not written anew for it.
#[test]
fn an_ftp_address_asks_for_the_password_in_its_tab_and_says_that_nothing_is_secret() {
    let server = ftp::tests::Server {
        tree: Tree::new(&["/a.txt"]),
        ..Default::default()
    };
    let port = server.start(1);
    let mut x = opened();
    let url = format!("ftp://ada@127.0.0.1:{port}");
    x.open_text(&url, &host(&OnceStarter::unavailable()));
    x.sync_surfaces();
    assert!(x.surfaces.tabs.order[0].label().not_secret());
    assert!(seen(&x, "Connect, not secret") && seen(&x, "Password"));
    let none = ModifiersState::empty();
    for c in ["r", "g", "h", "t"] {
        key(&mut x, c, none);
    }
    for _ in 0..3 {
        key(&mut x, "ArrowLeft", none);
    }
    key(&mut x, "i", none);
    let page = x.html.source.clone().unwrap();
    assert_eq!(page.lock().unwrap().field("password"), "right");
    key(&mut x, "Enter", none);
    until(&mut x, |x| seen(x, "a.txt"));
    assert!(server.heard().contains(&"PASS right".into()));
    let slot = &x.surfaces.tabs.order[0];
    assert!(!slot.label().url.contains("right") && slot.label().not_secret());
    assert_eq!(slot.remote_host(), Some("127.0.0.1"));
}

/// The address of a share, written in either way, opens the explorer. Here no system has the share, and the page says
/// what is missing instead of asking for a password.
#[test]
fn the_address_of_a_share_opens_the_explorer_and_says_what_the_system_lacks() {
    for typed in ["smb://Box/films/old", r"\\Box\films\old"] {
        let mut x = opened();
        x.open_text(typed, &host(&OnceStarter::unavailable()));
        x.sync_surfaces();
        let slot = &x.surfaces.tabs.order[0];
        assert_eq!(slot.label().url, "smb://box/films/old", "{typed}");
        assert_eq!(slot.remote_host(), Some("box"));
        assert_eq!(slot.place(), xiu_render::Place::RemoteNamed);
        assert!(!slot.label().not_secret() && slot.pty.is_none());
        let id = slot.id;
        assert!(x.html.folders.tabs[&id].ask.is_none());
        let missing = view::State::Failed(share::MISSING.into());
        until(&mut x, |x| {
            x.html.folders.tabs[&id].view().state(b"/films/old") == Some(&missing)
        });
        assert!(seen(&x, "box (shares)") && !seen(&x, "Password") && !seen(&x, "User"));
    }
    // One with a password in it opens nothing and is kept nowhere.
    let mut x = opened();
    x.open_text(
        "smb://ada:SECRET@box/films",
        &host(&OnceStarter::unavailable()),
    );
    x.sync_surfaces();
    assert!(x.html.folders.tabs.is_empty());
    let kept = x.shell.as_ref().unwrap().recents().words();
    assert!(!kept.contains("SECRET") && !kept.contains("box"), "{kept}");
}

/// The client asks in the tab, and the folder takes the tab when the server of files answers.
#[test]
fn an_sftp_address_turns_from_the_client_s_questions_into_the_folder() {
    use crate::tab::tests::{Turns, UNKNOWN_KEY, stand_in};
    use xiu_pty::lifecycle::Kind;
    let tree = Tree::new(&["/home/", "/home/ada/", "/home/ada/a.txt"]);
    let (first, ports) = stand_in(Kind::Linux, std::io::sink());
    let (from, to) = sftp::tests::pipes(&tree);
    // Nothing comes before the login.
    let (go, wait) = std::sync::mpsc::channel::<()>();
    struct Later(std::sync::mpsc::Receiver<()>, Box<dyn std::io::Read + Send>);
    impl std::io::Read for Later {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let _ = self.0.recv();
            self.1.read(buf)
        }
    }
    let first = first.with_data((Box::new(Later(wait, from)), to));
    let starter = Turns::new([first]);
    let mut x = opened();
    x.open_text("sftp://ada@box.test", &host(&starter));
    let id = x.surfaces.tabs.order[0].id;
    ports.says(UNKNOWN_KEY);
    let limit = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while x.surfaces.widget().is_none() {
        assert!(std::time::Instant::now() < limit);
        x.tab_wake(id);
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert_eq!(x.surfaces.tabs.order[0].shown_state(), "check key");
    assert!(!x.poll_folders(0, &mut None) && x.folder_tab().is_none());
    drop(go);
    until(&mut x, |x| x.folder_tab() == Some(id));
    until(&mut x, |x| seen(x, "a.txt"));
    let slot = &x.surfaces.tabs.order[0];
    assert!(slot.pty.is_none());
    assert_eq!(slot.label().url, "sftp://ada@box.test/home/ada");
    assert_eq!(slot.name(), "ada");
    // The client goes with the last that reads from it.
    x.close_child(id);
    x.html.folders.common = None;
    assert!(ports.closed());

    // A connection that has gone comes again in the same tab.
    let (again, _ports) = stand_in(Kind::Linux, std::io::sink());
    let again = again.with_data(sftp::tests::pipes(&tree));
    let starter = Turns::new([again]);
    assert_eq!(x.surfaces.tabs.order.len(), 1);
    let id = x.surfaces.tabs.order[0].id;
    let old = Tree::new(&["/a.txt"]);
    x.forget_tab_page(id);
    old.get().broken = true;
    x.show_folder(id, old.link("sftp://ada@box.test"), b"/home/ada".to_vec());
    x.sync_surfaces();
    until(&mut x, |x| seen(x, "Connect again"));
    x.press_folders("yes");
    // As the window does it: what a folder asks for is granted where the choices of a new tab are opened.
    assert!(x.open_chosen(&host(&starter)));
    assert_eq!(starter.calls(), 1);
    until(&mut x, |x| seen(x, "a.txt"));
    assert_eq!(x.surfaces.tabs.order.len(), 1);
    assert_eq!(x.folder_tab(), Some(id));

    // A terminal there is an SSH tab that starts in the folder.
    let ssh = OnceStarter::unavailable();
    x.press_folders("terminal");
    x.grant_folders(&host(&ssh));
    let args = ssh.args.lock().unwrap().clone();
    let there = "-oRemoteCommand=cd -- '/home/ada'; exec \"$SHELL\" -l";
    assert!(args.iter().any(|arg| arg == there), "{args:?}");
    assert!(args.ends_with(&["--".into(), "ada@box.test".into()]));
    let slot = x.surfaces.tabs.current().unwrap();
    assert_eq!(slot.label().url, "ssh://ada@box.test");
    // And from that tab back to its files.
    let id = slot.id;
    assert!(slot.files_menu().is_some());
    let sftp = OnceStarter::unavailable();
    x.open_files_there(id, &host(&sftp));
    assert!(sftp.args.lock().unwrap().ends_with(&["sftp".into()]));
    let slot = x.surfaces.tabs.current().unwrap();
    assert_eq!(slot.label().url, "sftp://ada@box.test");
    assert!(slot.files_menu().is_none());
}

/// Somebody is closing the tab when the folder comes.
#[test]
fn a_tab_that_closes_does_not_become_a_folder() {
    use crate::tab::tests::stand_in;
    use crate::window::CloseTarget;
    let tree = Tree::new(&["/home/", "/home/ada/"]);
    let (first, _ports) = stand_in(xiu_pty::lifecycle::Kind::Linux, std::io::sink());
    let first = first.with_data(sftp::tests::pipes(&tree));
    let mut x = opened();
    x.open_text("sftp://ada@box.test", &host(&first));
    let id = x.surfaces.tabs.order[0].id;
    x.surfaces
        .get_mut(id)
        .unwrap()
        .request_close(0, CloseTarget::Tab);
    let limit = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !x.html.folders.knocks.is_empty() {
        assert!(std::time::Instant::now() < limit);
        x.hear_knocks();
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert!(x.surfaces.get_mut(id).is_some() && x.html.folders.tabs.is_empty());
}

/// The keys of the guide reach the folder through all that the window itself does with keys.
#[test]
fn every_key_of_the_guide_does_what_it_says() {
    const CTRL: ModifiersState = ModifiersState::CONTROL;
    const ALT: ModifiersState = ModifiersState::ALT;
    let none = ModifiersState::empty();
    let both = CTRL | ModifiersState::SHIFT;
    let tree = Tree::new(&["/f/", "/f/in.txt", "/z.txt"]);
    let mut x = opened();
    x.forget_tab_page(1);
    x.show_folder(1, tree.link("sftp://ada@box.test"), b"/".to_vec());
    x.sync_surfaces();
    until(&mut x, |x| seen(x, "z.txt"));
    let path = |x: &mut Xiu<()>| x.folder_now().unwrap().0.view().path.clone();
    let ask = |x: &mut Xiu<()>| x.folder_now().unwrap().0.ask.clone();
    let looks = [
        ("1", view::Look::Icons),
        ("3", view::Look::Columns),
        ("4", view::Look::Gallery),
        ("2", view::Look::List),
    ];
    for (name, look) in looks {
        key(&mut x, name, ALT);
        assert_eq!(x.folder_now().unwrap().0.view().how.look, look);
    }
    // These are the tabs of the window in every tab.
    assert!(matches!(key(&mut x, "2", CTRL), TabKey::Select(_)));
    key(&mut x, "Home", none);
    for open in ["o", "ArrowDown"] {
        key(&mut x, open, CTRL);
        assert_eq!(path(&mut x), b"/f", "{open}");
        key(&mut x, "ArrowUp", ALT);
        assert_eq!(path(&mut x), b"/");
        until(&mut x, |x| seen(x, "z.txt"));
    }
    key(&mut x, "ArrowLeft", ALT);
    assert_eq!(path(&mut x), b"/f");
    key(&mut x, "ArrowRight", ALT);
    assert_eq!(path(&mut x), b"/");
    until(&mut x, |x| seen(x, "z.txt"));

    key(&mut x, "End", none);
    for rename in ["Enter", "F2"] {
        key(&mut x, rename, none);
        assert!(matches!(ask(&mut x), Some(explorer::Ask::Name(_))));
        key(&mut x, "Escape", none);
    }
    key(&mut x, "Enter", ALT);
    assert!(matches!(ask(&mut x), Some(explorer::Ask::Facts(..))));
    key(&mut x, "Escape", none);
    key(&mut x, "Delete", none);
    assert!(matches!(ask(&mut x), Some(explorer::Ask::Delete(_))));
    key(&mut x, "Escape", none);
    key(&mut x, "l", CTRL);
    assert_eq!(ask(&mut x), Some(explorer::Ask::Way));
    key(&mut x, "Escape", none);
    key(&mut x, " ", none);
    assert!(x.folder_now().unwrap().0.large);
    key(&mut x, "Escape", none);
    assert!(!x.folder_now().unwrap().0.large);
    key(&mut x, "h", CTRL);
    assert!(x.folder_now().unwrap().0.view().hidden);
    key(&mut x, "F9", none);
    assert!(x.folder_now().unwrap().1.side_hidden);
    // What is known of it, at the right: there, or the line says why this window has no room for it.
    key(&mut x, "i", CTRL);
    let (folder, common) = x.folder_now().unwrap();
    assert_eq!(common.info, folder.no_info().is_none());
    assert_eq!(folder.message.is_some(), folder.no_info().is_some());
    key(&mut x, "j", CTRL);
    let menu = x.folder_now().unwrap().0.menu.clone().unwrap();
    assert!(menu.items.iter().any(|(press, ..)| press == "group-menu"));
    key(&mut x, "Escape", none);
    assert!(x.folder_now().unwrap().0.menu.is_none());

    let act = |x: &mut Xiu<()>| x.folder_now().unwrap().1.clip.as_ref().map(|c| c.act);
    key(&mut x, "x", CTRL);
    assert_eq!(act(&mut x), Some(jobs::Act::Move));
    key(&mut x, "c", CTRL);
    assert_eq!(act(&mut x), Some(jobs::Act::Copy));
    key(&mut x, "Home", none);
    key(&mut x, "o", CTRL);
    key(&mut x, "v", CTRL);
    until(&mut x, |_| tree.file("/f/z.txt").is_some());
    assert!(tree.file("/z.txt").is_some());
    until(&mut x, |x| seen(x, "z.txt"));
    key(&mut x, "End", none);
    key(&mut x, "d", CTRL);
    until(&mut x, |_| tree.paths().len() == 5);
    key(&mut x, "n", both);
    until(&mut x, |_| tree.paths().contains(&"/f/New folder".into()));
    until(&mut x, |x| seen(x, "New folder"));
    key(&mut x, "Escape", none);
    key(&mut x, "z", CTRL);
    until(&mut x, |_| !tree.paths().contains(&"/f/New folder".into()));
    // Pasted and moved, although it was only copied.
    key(&mut x, "End", none);
    key(&mut x, "c", CTRL);
    let one = x.folder_now().unwrap().1.clip.as_ref().unwrap().items[0].clone();
    let one = String::from_utf8(one).unwrap();
    key(&mut x, "ArrowUp", ALT);
    key(&mut x, "v", both);
    until(&mut x, |x| tree.file(&one).is_none() || seen(x, "Skip"));
    // The search is a field, and its letters are no commands.
    key(&mut x, "f", CTRL);
    assert_eq!(x.folder_now().unwrap().0.focus, "filter");
}

/// Another program lets files go over a folder: they are copied there, and only onto what can take them.
#[test]
fn files_of_another_program_are_copied_to_where_they_are_let_go() {
    let (folder, path) = folder();
    let tree = Tree::new(&["/f/", "/old.txt"]);
    let mut x = opened();
    x.forget_tab_page(1);
    x.show_folder(1, tree.link("sftp://ada@box.test"), b"/".to_vec());
    x.sync_surfaces();
    until(&mut x, |x| seen(x, "old.txt"));
    let files = [folder.0.join("a.txt"), folder.0.join("inner")];
    let here = |x: &mut Xiu<()>| x.folder_now().unwrap().0.mouse.drag.is_some();
    // Where the window cannot tell the place it is the folder that is seen.
    for file in &files {
        assert!(x.file_event(&WindowEvent::HoveredFile(file.clone())));
    }
    let words = |x: &mut Xiu<()>| x.folder_now().unwrap().0.drag_words();
    assert_eq!(words(&mut x).unwrap(), "Copy 2 things to ada@box.test");
    for file in &files {
        assert!(x.file_event(&WindowEvent::DroppedFile(file.clone())));
    }
    assert_eq!(tree.paths(), ["/f", "/old.txt"]);
    assert!(x.flush_file_drop(1) && !here(&mut x));
    until(&mut x, |x| seen(x, "a.txt") && seen(x, "inner"));
    until(&mut x, |_| tree.file("/inner/deep.txt").is_some());
    assert_eq!(tree.file("/a.txt").as_deref(), Some(&b"words of a"[..]));
    assert!(files.iter().all(|file| file.exists()));

    // Over a folder it goes into that one. `Shift` moves.
    let hover = |x: &mut Xiu<()>, file: &std::path::Path| {
        assert!(x.file_event(&WindowEvent::HoveredFile(file.to_owned())));
    };
    hover(&mut x, &files[0]);
    let at = place(&x, "f");
    let shift = Mods {
        shift: true,
        ..Mods::default()
    };
    x.aim_outside(Some(at), shift, 2);
    assert_eq!(words(&mut x).unwrap(), "Move one thing to f");
    x.let_go_outside();
    until(&mut x, |_| tree.file("/f/a.txt").is_some());
    until(&mut x, |_| !files[0].exists());

    // It went away again, or the mouse is this window's: nothing is dragged.
    hover(&mut x, &files[1]);
    assert!(x.file_event(&WindowEvent::HoveredFileCancelled) && !here(&mut x));
    hover(&mut x, &files[1]);
    x.folder_event(Event::Move, at, 3);
    assert!(!here(&mut x));
    // A question comes first.
    x.press_folders("ask-way");
    let before = tree.paths();
    assert!(x.file_event(&WindowEvent::DroppedFile(files[1].clone())));
    assert!(!x.flush_file_drop(4) && x.surfaces.message.take().is_some());
    assert_eq!(tree.paths(), before);
    x.press_folders("no");

    // A folder that comes from outside can be kept at the side, a file cannot.
    let kept = |x: &mut Xiu<()>| x.folder_now().unwrap().1.favourites.len();
    let count = kept(&mut x);
    for (file, more) in [(folder.0.join("page.html"), 0), (files[1].clone(), 1)] {
        hover(&mut x, &file);
        let side = Some(pointer::Target::Side(0));
        let (e, _) = x.folder_now().unwrap();
        e.aim_at(side, [10., 80.], Mods::default(), 5);
        x.let_go_outside();
        assert_eq!(kept(&mut x), count + more);
    }

    // Onto the folder where it is already nothing happens.
    x.forget_tab_page(1);
    x.show_folder(1, explorer::here(), local::bytes(&folder.0));
    x.sync_surfaces();
    until(&mut x, |x| seen(x, "inner"));
    hover(&mut x, &files[1]);
    let (e, _) = x.folder_now().unwrap();
    assert!(e.mouse.drag.as_ref().unwrap().act.is_none(), "{path}");
    assert!(!e.mouse.drag.as_ref().unwrap().goes_out());
    x.let_go_outside();
    assert!(x.folder_now().unwrap().0.message.is_some());
}

/// Only what is on this computer goes to other programs, and by its whole path.
#[test]
fn what_a_server_has_is_not_given_to_other_programs() {
    let (folder, _) = folder();
    let mut x = opened();
    x.forget_tab_page(1);
    x.show_folder(1, explorer::here(), local::bytes(&folder.0));
    let (e, _) = x.folder_now().unwrap();
    let file = local::bytes(&folder.0.join("a.txt"));
    e.begin_drag(explorer::here(), vec![file.clone()], None, [0.; 2], 0);
    let drag = e.mouse.drag.as_ref().unwrap();
    assert!(drag.goes_out());
    let paths = outside::paths_of(drag).unwrap();
    assert_eq!(std::fs::read(&paths[0]).unwrap(), b"words of a");
    let far = Tree::new(&["/a.txt"]).link("sftp://ada@box.test");
    // Also where this computer has a file of the same path.
    e.begin_drag(far, vec![file.clone()], None, [0.; 2], 0);
    assert!(outside::paths_of(e.mouse.drag.as_ref().unwrap()).is_err());
    e.begin_drag(explorer::here(), vec![file], Some(0), [0.; 2], 0);
    assert!(!e.mouse.drag.as_ref().unwrap().goes_out());
    e.pointer_away();
    assert!(e.mouse.drag.is_none());
}

/// The system's program holds the folder in a tab of its own, and the same menu that began it ends it.
#[test]
fn a_folder_elsewhere_is_attached_and_taken_off_again() {
    use crate::tab::tests::stand_in;
    let (starter, _ports) = stand_in(xiu_pty::lifecycle::Kind::Linux, std::io::sink());
    let mut x = opened();
    let link = Tree::new(&["/srv/", "/srv/a.txt"]).link("sftp://ada@box.test:2222");
    x.forget_tab_page(1);
    x.show_folder(1, link.clone(), b"/srv".to_vec());
    x.sync_surfaces();
    until(&mut x, |x| seen(x, "a.txt"));
    let offers = |x: &mut Xiu<()>| {
        x.press_folders("share-menu");
        let menu = x.folder_now().unwrap().0.menu.take().unwrap();
        menu.items
            .into_iter()
            .map(|(press, ..)| press)
            .collect::<std::collections::HashSet<_>>()
    };
    assert!(offers(&mut x).contains("attach"));
    let program = std::path::Path::new("/usr/bin/sshfs");
    x.attach_with(program, "X:", &link, b"/srv", &host(&starter));
    assert_eq!(
        starter.program.lock().unwrap().as_deref(),
        Some("/usr/bin/sshfs")
    );
    assert_eq!(
        starter.args.lock().unwrap()[..2],
        ["ada@box.test:/srv", "X:"]
    );
    let tab = x.surfaces.tabs.order[1].id;
    x.choose(1);
    x.sync_surfaces();
    let now = offers(&mut x);
    assert!(
        now.contains("take-off") && !now.contains("attach"),
        "{now:?}"
    );
    x.press_folders("take-off");
    x.grant_folders(&host(&OnceStarter::unavailable()));
    assert!(
        x.surfaces
            .get_mut(tab)
            .is_some_and(|tab| tab.close_target().is_some())
    );
    x.retire(tab);
    x.choose(1);
    x.sync_surfaces();
    assert!(offers(&mut x).contains("attach"));
    // An FTP server is no such place.
    let ftp = Tree::new(&["/a.txt"]).link("ftp://box.test");
    x.show_folder(1, ftp, b"/".to_vec());
    x.sync_surfaces();
    let none = offers(&mut x);
    assert!(!none.contains("attach") && !none.contains("take-off"));
}

#[test]
fn a_page_that_stopped_is_written_again() {
    let mut x = opened();
    let tree = Tree::new(&["/a.txt"]);
    x.forget_tab_page(1);
    x.show_folder(1, tree.link("sftp://a@one.test"), b"/".to_vec());
    x.sync_surfaces();
    until(&mut x, |x| seen(x, "a.txt"));
    // The renderer goes, and with it the page.
    x.end_html();
    assert!(x.html.source.is_none());
    x.sync_surfaces();
    assert!(seen(&x, "a.txt"));
    assert_eq!(x.surfaces.tabs.order.len(), 1);
    // A closed tab leaves nothing behind.
    x.new_tab(true, &host(&OnceStarter::unavailable()));
    x.close_child(1);
    assert!(x.html.folders.tabs.is_empty());
}
