use super::super::fake::Tree;
use super::super::pointer::{Event, Mods, ROW, SIDE, TOOLS, Target};
use super::*;
use std::time::{Duration, Instant};

const ADDRESS: &str = "sftp://ada@example.test";

struct Desk {
    x: Explorer,
    common: Common,
    tree: Tree,
}

/// A folder tab at the top of a made-up server.
fn desk(paths: &[&str]) -> Desk {
    let tree = Tree::new(paths);
    let mut common = Common::new(Vec::new());
    let link = tree.link(ADDRESS);
    let x = Explorer::new(link, b"/".to_vec(), &mut common, Arc::new(|| {}));
    let mut desk = Desk { x, common, tree };
    desk.until(|d| d.x.view().state(b"/") == Some(&State::Ready));
    desk
}

impl Desk {
    fn until(&mut self, done: impl Fn(&Self) -> bool) {
        let limit = Instant::now() + Duration::from_secs(10);
        while !done(self) {
            assert!(Instant::now() < limit, "it did not come");
            std::thread::sleep(Duration::from_millis(1));
            self.x.hear(&mut self.common);
        }
    }

    fn names(&self) -> Vec<String> {
        let rows = self.x.view().rows().iter();
        rows.map(|r| plain(r.item.name())).collect()
    }

    fn pick(&mut self, name: &str) {
        let at = self.names().iter().position(|n| n == name);
        let at = at.unwrap_or_else(|| panic!("{name} in {:?}", self.names()));
        self.x.view_mut().pick(at);
    }

    fn press(&mut self, press: &str) {
        self.x.press(press, [300., 44.], &mut self.common);
    }

    fn key(&mut self, name: &str, mods: Mods) -> bool {
        self.key_at(name, mods, 0)
    }

    fn key_at(&mut self, name: &str, mods: Mods, ms: u64) -> bool {
        let text = (name.chars().count() == 1).then_some(name);
        self.x.key(name, text, mods, ms, &mut self.common)
    }

    fn chosen(&self) -> String {
        let view = self.x.view();
        assert_eq!(view.chosen.len(), 1);
        let item = view.at_cursor().unwrap();
        assert!(view.chosen.contains(&item.path));
        plain(item.name())
    }

    fn mouse(&mut self, event: Event, at: [f32; 2], press: Option<&str>, now: u64) -> bool {
        let none = Mods::default();
        self.x
            .pointer(event, at, press, none, now, &mut self.common)
    }

    /// Where a row of the list is.
    fn row(&self, at: usize) -> [f32; 2] {
        [SIDE + 60., TOOLS + ROW * (at as f32 + 1.5)]
    }

    fn click(&mut self, at: usize, now: u64) {
        let (point, press) = (self.row(at), format!("n:0:0:{at}"));
        assert!(self.mouse(Event::Down { secondary: false }, point, Some(&press), now));
        assert!(self.mouse(Event::Up, point, Some(&press), now));
    }
}

const CTRL: Mods = Mods {
    ctrl: true,
    shift: false,
    alt: false,
};

/// Who somebody is on a share is the system's question, in its own window. The page has no field for it.
#[test]
fn a_share_that_wants_a_name_lets_the_system_ask_once_and_no_other_place_does() {
    let open = |address: &str, lets_in: bool| {
        let tree = Tree::new(&["/films/", "/films/a.txt", "/music/", "/music/b.txt"]);
        tree.get().wants_name = Some(lets_in);
        let mut common = Common::new(Vec::new());
        let link = tree.link(address);
        let x = Explorer::new(link, b"/films".to_vec(), &mut common, Arc::new(|| {}));
        Desk { x, common, tree }
    };
    fn signs(d: &Desk) -> Vec<String> {
        let asked = d.tree.get().asked.clone();
        let signs = asked.into_iter().filter(|a| a.starts_with("sign"));
        signs.collect()
    }
    fn lists(d: &Desk) -> usize {
        let asked = d.tree.get().asked.clone();
        asked.iter().filter(|a| a.starts_with("list")).count()
    }
    let failed =
        |d: &Desk, folder: &[u8]| matches!(d.x.view().state(folder), Some(State::Failed(_)));

    let mut d = open("smb://box", true);
    // While the window of the system is open, which can be long, the share answers whoever else asks.
    let (link, free) = (
        d.x.view().link.clone(),
        Arc::new(std::sync::Mutex::new(None)),
    );
    let found = free.clone();
    d.tree.get().window = Some(Box::new(move || {
        let (tell, told) = std::sync::mpsc::channel();
        std::thread::spawn(move || tell.send(link.lock().room(b"/")));
        *found.lock().unwrap() = Some(told.recv_timeout(Duration::from_secs(5)).is_ok());
    }));
    d.until(|d| d.x.view().state(b"/films") == Some(&State::Ready));
    assert_eq!(*free.lock().unwrap(), Some(true));
    assert_eq!(
        (d.names(), signs(&d)),
        (vec!["a.txt".to_owned()], vec!["sign /films".to_owned()])
    );
    assert!(d.x.ask.is_none() && !d.x.fields.contains_key("password"));

    // Whoever says no there is not asked again in this tab, however often the folder is looked at.
    let mut d = open("smb://box", false);
    d.until(|d| signs(d).len() == 1 && failed(d, b"/films"));
    assert_eq!(
        d.x.view().state(b"/films"),
        Some(&State::Failed("Who are you?".into()))
    );
    let before = lists(&d);
    d.press("reload");
    d.until(|d| lists(d) > before && failed(d, b"/films"));
    assert_eq!(signs(&d), ["sign /films"]);
    assert!(d.x.ask.is_none());
    // Another share of that computer has its own question.
    d.x.go(b"/music".to_vec(), &mut d.common);
    d.until(|d| signs(d).len() == 2 && failed(d, b"/music"));
    assert_eq!(signs(&d)[1], "sign /music");

    // A server that is no share is never signed in to by the system.
    let mut d = open(ADDRESS, true);
    d.until(|d| failed(d, b"/films"));
    d.press("reload");
    let before = lists(&d);
    d.until(|d| lists(d) > before && failed(d, b"/films"));
    assert!(signs(&d).is_empty());
}

/// A share's names follow the rules of Windows, its way is an address, and it has neither terminal nor recycle bin.
#[test]
fn a_share_is_a_place_of_its_own_in_the_explorer() {
    let tree = Tree::new(&["/films/", "/films/a.txt"]);
    let mut common = Common::new(Vec::new());
    let link = tree.link("smb://box");
    assert!(link.at.share() && link.at.windows_names() && !link.at.here() && !link.at.not_secret());
    assert!(!tree.link(ADDRESS).at.windows_names());
    let x = Explorer::new(link, b"/films".to_vec(), &mut common, Arc::new(|| {}));
    let mut d = Desk { x, common, tree };
    d.until(|d| d.x.view().state(b"/films") == Some(&State::Ready));
    assert_eq!(
        address(&d.x.view().link, &d.x.view().path),
        "smb://box/films"
    );
    let labels: Vec<_> = steps(d.x.view())
        .into_iter()
        .map(|(label, _)| label)
        .collect();
    assert_eq!(labels, ["box (shares)", "films"]);
    // A name that Windows cannot have is refused before the other computer hears of it.
    d.pick("a.txt");
    d.press("rename");
    d.x.fields.insert("name", "a:b.txt".into());
    d.press("name-go");
    assert!(d.x.wrong.is_some(), "{:?}", d.x.ask);
    assert!(!d.tree.get().asked.iter().any(|a| a.starts_with("rename")));
    d.x.ask = None;
    d.press("terminal");
    assert_eq!(d.x.message.as_deref(), Some("A share has no terminal."));
    assert!(d.x.wishes.is_empty());
    // Deleting there is for good, and the menu and the question say so.
    d.pick("a.txt");
    d.x.open_menu([300., 300.], &d.common);
    let menu = d.x.menu.take().unwrap();
    let words: Vec<_> = menu
        .items
        .iter()
        .map(|(_, words, _)| words.as_str())
        .collect();
    assert!(words.contains(&"Delete for good") && !words.contains(&"Move to the recycle bin"));
    assert!(!words.iter().any(|w| w.contains("Attach")));
    // Only a folder over SSH can become one of this computer.
    assert_eq!(attaching(&d.x.view().link, &d.common), None);
    assert!(attaching(&d.tree.link(ADDRESS), &d.common).is_some());
    d.press("delete");
    assert!(matches!(&d.x.ask, Some(Ask::Delete(items)) if items.len() == 1));
    assert_eq!(d.tree.file("/films/a.txt").unwrap(), b"/films/a.txt");
}

#[test]
fn an_ftp_server_is_told_the_password_once_and_it_is_kept_nowhere() {
    let server = super::super::ftp::tests::Server {
        tree: Tree::new(&["/pub/", "/pub/a.txt"]),
        modern: true,
        ..Default::default()
    };
    let port = server.start(2);
    let address = format!("ftp://ada@127.0.0.1:{port}");
    let mut common = Common::new(Vec::new());
    let link = Link::closed(&address);
    let x = Explorer::new(link, b"/pub".to_vec(), &mut common, Arc::new(|| {}));
    let tree = server.tree.clone();
    let mut d = Desk { x, common, tree };
    assert_eq!(
        (&d.x.ask, d.x.focus.as_str()),
        (&Some(Ask::Login), "password")
    );
    assert_eq!(d.x.fields["user"], "ada");
    assert!(server.heard().is_empty(), "nobody has said yes yet");
    // A password in the field for the name would stand in the address of the tab.
    d.x.fields.insert("user", "ada:wrong".into());
    d.press("log-in");
    assert!(!d.x.knocks && d.x.wrong.is_some() && server.heard().is_empty());
    d.x.fields.insert("user", "ada".into());
    d.x.fields.insert("password", "wrong".into());
    d.press("log-in");
    assert_eq!(d.x.fields["password"], "");
    d.until(|d| !d.x.knocks);
    // The server says the password again. That is not shown.
    assert!(!d.x.wrong.as_ref().unwrap().contains("wrong"));
    assert_eq!(d.x.ask, Some(Ask::Login));
    d.x.fields.insert("password", "right".into());
    d.press("log-in");
    d.until(|d| d.names() == ["a.txt"]);
    assert_eq!(d.x.ask, None);
    assert_eq!(d.x.view().link.at.address, address);
    assert!(d.x.fields.values().all(|value| value != "right"));
}

#[test]
fn a_lost_connection_is_asked_for_again() {
    for (address, again) in [("ftp://example.test", Ask::Login), (ADDRESS, Ask::Again)] {
        let tree = Tree::new(&["/a.txt"]);
        let mut common = Common::new(Vec::new());
        let link = tree.link(address);
        let x = Explorer::new(link, b"/".to_vec(), &mut common, Arc::new(|| {}));
        let mut d = Desk { x, common, tree };
        d.until(|d| d.names() == ["a.txt"]);
        d.tree.get().broken = true;
        d.press("reload");
        d.until(|d| d.x.ask == Some(again.clone()));
        if again == Ask::Again {
            d.press("yes");
            let Some(Wish::Again(to)) = d.x.wishes.first() else {
                panic!("no wish");
            };
            assert_eq!(*to, format!("{ADDRESS}/"));
        }
    }
}

#[test]
fn a_double_click_opens_and_the_ways_back_lead_back() {
    let mut d = desk(&["/a/", "/a/inner.txt", "/b.txt"]);
    d.press("list");
    assert_eq!(d.names(), ["a", "b.txt"]);
    d.click(0, 1000);
    assert_eq!(d.x.view().path, b"/");
    d.click(0, 1200);
    d.until(|d| d.names() == ["inner.txt"]);
    assert_eq!(title(d.x.view()), "a");
    d.press("back");
    d.until(|d| d.names() == ["a", "b.txt"]);
    assert!(d.x.view().can_forward() && !d.x.view().can_back());
    d.press("forward");
    d.until(|d| d.names() == ["inner.txt"]);
    // Two clicks far apart are two clicks.
    d.press("above");
    d.until(|d| d.names() == ["a", "b.txt"]);
    d.click(0, 5000);
    d.click(0, 9000);
    assert_eq!(d.x.view().path, b"/");
}

#[test]
fn borders_move_and_fit_and_headings_come_and_go() {
    let long = format!("/{}.txt", "w".repeat(50));
    let mut d = desk(&["/a/", &long]);
    let drag = |d: &mut Desk, press: &str, by: f32, now: u64| {
        let down = Event::Down { secondary: false };
        assert!(d.mouse(down, [400., 60.], Some(press), now));
        assert!(d.mouse(Event::Move, [400. + by, 60.], None, now));
        assert!(d.mouse(Event::Up, [400. + by, 60.], None, now));
    };
    // To the left the size gets wider.
    let [_, _, size, _] = d.common.widths;
    drag(&mut d, "edge:2", -30., 0);
    assert_eq!(d.common.widths[2], size + 30.);
    assert!(std::mem::take(&mut d.common.changed), "it is kept");
    drag(&mut d, "side-edge", 50., 0);
    assert_eq!(d.x.side_width(&d.common), SIDE + 50.);
    drag(&mut d, "side-edge", -5000., 0);
    assert!(d.x.side_width(&d.common) >= 100.);
    // Twice on the border: the longest name has room.
    d.press("columns");
    let before = d.common.column;
    drag(&mut d, "column-edge:0:1", 40., 1000);
    assert_eq!(d.common.column, before + 20.);
    drag(&mut d, "column-edge:0:0", 0., 5000);
    assert_eq!(d.common.column, before + 20.);
    drag(&mut d, "column-edge:0:0", 0., 5100);
    assert!(d.common.column > 50. * 7., "{}", d.common.column);
    // The right button on a heading.
    d.press("list");
    let down = Event::Down { secondary: true };
    assert!(d.mouse(down, [500., 60.], Some("by-size"), 9000));
    assert!(d.mouse(Event::Up, [500., 60.], Some("by-size"), 9000));
    let menu = d.x.menu.as_ref().unwrap();
    assert!(menu.items.iter().any(|(press, ..)| *press == "head-size"));
    assert_eq!(d.x.view().how.by, By::Name);
    d.press("head-size");
    assert_eq!(d.common.off, [false, false, true, false]);
    d.press("head-size");
    assert_eq!(d.common.off, [false; 4]);
}

/// The way in which a folder is looked at is there again when one comes back, also in another window.
#[test]
fn each_folder_keeps_its_look() {
    let mut d = desk(&["/a/", "/a/b.txt"]);
    d.press("icons");
    let four = d.x.across(0, &d.common);
    d.press("large");
    assert!(d.x.across(0, &d.common) < four);
    d.x.go(b"/a".to_vec(), &mut d.common);
    assert_eq!(d.x.view().how.big, 1);
    d.press("list");
    d.press("by-size");
    d.press("above");
    let how = d.x.view().how;
    assert_eq!((how.look, how.big, how.by), (Look::Icons, 2, By::Name));
    let mut other = Common::from_words(&d.common.words());
    let link = d.tree.link(ADDRESS);
    let x = Explorer::new(link, b"/a".to_vec(), &mut other, Arc::new(|| {}));
    assert_eq!((x.view().how.look, x.view().how.by), (Look::List, By::Size));
}

#[test]
fn a_new_name_is_checked_and_another_ending_is_asked_about() {
    let mut d = desk(&["/a.txt", "/b.txt"]);
    d.pick("a.txt");
    assert!(d.key("Enter", Mods::default()));
    assert_eq!(d.x.focus, "name");
    for bad in ["../c.txt", "", "a/b"] {
        d.x.fields.insert("name", bad.into());
        d.press("name-go");
        assert!(d.x.wrong.is_some(), "{bad}");
    }
    d.x.fields.insert("name", "a.exe".into());
    d.press("name-go");
    assert!(matches!(d.x.ask, Some(Ask::Ending(..))));
    assert_eq!(d.tree.paths(), ["/a.txt", "/b.txt"]);
    d.press("yes");
    d.until(|d| d.names() == ["a.exe", "b.txt"]);
    // It does not take the place of another.
    d.pick("b.txt");
    d.press("rename");
    d.x.fields.insert("name", "a.exe".into());
    d.press("name-go");
    d.press("yes");
    d.until(|d| d.x.message.is_some());
    assert_eq!(d.tree.paths(), ["/a.exe", "/b.txt"]);
    // What was renamed gets its old name back.
    d.press("undo");
    d.until(|d| d.names() == ["a.txt", "b.txt"]);
    d.press("undo");
    assert_eq!(d.x.message.as_deref(), Some("There is nothing to undo."));
}

#[test]
fn what_goes_for_good_goes_only_after_a_yes() {
    let mut d = desk(&["/a.txt", "/f/", "/f/in.txt"]);
    d.press("all");
    assert!(d.key("Delete", Mods::default()));
    let Some(Ask::Delete(items)) = &d.x.ask else {
        panic!("no question");
    };
    assert_eq!(items.len(), 2);
    // The answer that changes nothing has the keys.
    assert_eq!(d.x.focus, "no");
    d.press("no");
    assert!(d.common.tasks.is_empty());
    assert_eq!(d.tree.paths().len(), 3);
    d.press("delete");
    d.press("yes");
    d.until(|d| d.names().is_empty() && d.common.tasks.is_empty());
    assert!(d.tree.paths().is_empty());
}

#[test]
fn a_cut_thing_moves_and_a_copied_one_stays() {
    let mut d = desk(&["/a.txt", "/f/"]);
    d.pick("a.txt");
    assert!(d.key("c", CTRL));
    d.x.go(b"/f".to_vec(), &mut d.common);
    d.press("paste");
    d.until(|d| d.names() == ["a.txt"] && d.common.tasks.is_empty());
    assert_eq!(d.tree.paths(), ["/a.txt", "/f", "/f/a.txt"]);
    // The same name is there: nothing is written over without a question.
    d.press("paste");
    d.until(|d| d.common.asks().is_some());
    // A transfer question owns the keys even though it has no text field.
    d.x.view_mut().chosen.clear();
    assert!(!d.key("a", Mods::default()));
    assert!(d.x.view().chosen.is_empty());
    let id = d.common.asks().unwrap().id;
    // A press for another question than this one does nothing.
    let asked = d.common.asks().unwrap().job.state().asked;
    d.press(&format!("job:{id}:{}:replace", asked + 1));
    d.press(&format!("job:{id}:{asked}:both"));
    d.until(|d| d.common.tasks.is_empty() && d.names().len() == 2);
    d.press("all");
    d.press("cut");
    d.press("above");
    d.press("new-folder");
    d.until(|d| d.names().contains(&"New folder".into()));
    d.x.go(b"/New folder".to_vec(), &mut d.common);
    d.press("paste");
    d.until(|d| d.names().len() == 2 && d.common.tasks.is_empty());
    assert!(d.common.clip.is_none());
    assert!(!d.tree.paths().iter().any(|p| p.starts_with("/f/")));
}

#[test]
fn the_second_click_of_two_answers_no_other_question() {
    let mut d = desk(&["/a", "/b", "/f/", "/f/a", "/f/b"]);
    let link = d.x.view().link.clone();
    let items = vec![b"/a".to_vec(), b"/b".to_vec()];
    let to = Some((link.clone(), b"/f".to_vec()));
    d.x.carry(Act::Copy, &link, items, to, &mut d.common);
    let asks = |d: &Desk, number| {
        let task = d.common.asks();
        task.is_some_and(|task| task.job.state().asked == number)
    };
    d.until(|d| asks(d, 1));
    let id = d.common.asks().unwrap().id;
    d.press(&format!("job:{id}:1:replace"));
    let since = Instant::now();
    d.until(|d| asks(d, 2));
    // On the new page the same button stands in the same place.
    d.press(&format!("job:{id}:2:replace"));
    let soon = since.elapsed() < TWICE;
    std::thread::sleep(Duration::from_millis(20));
    assert!(asks(&d, 2) || !soon);
    std::thread::sleep(TWICE);
    d.press(&format!("job:{id}:2:skip"));
    d.until(|d| d.common.tasks.is_empty());
    assert_eq!(d.tree.file("/f/a").unwrap(), b"/a");
    assert!(!soon || d.tree.file("/f/b").unwrap() == b"/f/b");
}

#[test]
fn a_file_of_a_server_is_never_started_and_comes_only_when_it_is_asked_for() {
    let mut d = desk(&["/run.exe", "/page.html", "/note.txt"]);
    d.pick("run.exe");
    d.press("open");
    assert!(matches!(d.x.ask, Some(Ask::Fetch(_))));
    assert!(d.x.wishes.is_empty() && d.common.tasks.is_empty());
    d.press("no");
    // A page of a server is a text.
    for name in ["page.html", "note.txt"] {
        d.pick(name);
        d.press("open");
        d.until(|d| matches!(d.x.peek, Some((_, Peek::Text(_)))));
        assert!(d.x.large && d.x.wishes.is_empty());
        d.press("end-look");
    }
}

#[test]
fn a_file_of_this_computer_is_opened_only_after_a_yes() {
    let folder = crate::page::tests::Folder::new();
    std::fs::write(folder.0.join("a.zzz"), "x").unwrap();
    let mut common = Common::new(Vec::new());
    let path = super::super::local::bytes(&folder.0);
    let x = Explorer::new(here(), path, &mut common, Arc::new(|| {}));
    let tree = Tree::default();
    let mut d = Desk { x, common, tree };
    d.until(|d| d.names() == ["a.zzz"]);
    d.pick("a.zzz");
    d.press("open");
    assert!(d.x.wishes.is_empty() && matches!(d.x.ask, Some(Ask::Program(_))));
    d.press("yes");
    let [Wish::Program(path)] = d.x.wishes.as_slice() else {
        panic!("no wish");
    };
    assert!(path.ends_with("a.zzz"));
}

#[test]
fn the_place_names_the_computer_or_server_and_every_step_retains_its_original_bytes() {
    let tree = Tree::default();
    for (address, label) in [
        ("", "This computer"),
        (ADDRESS, "example.test (SFTP)"),
        ("ftp://box.test:2121", "box.test:2121 (FTP)"),
    ] {
        let v = View::new(tree.link(address), b"/folder/raw\xff".to_vec());
        let parts = steps(&v);
        assert_eq!(
            parts,
            [
                (label.into(), &b"/"[..]),
                ("folder".into(), b"/folder"),
                ("raw[FF]".into(), b"/folder/raw\xff"),
            ]
        );
    }
    if cfg!(windows) {
        let folder = crate::page::tests::Folder::new();
        let local = super::super::local::bytes(&folder.0);
        let v = View::new(tree.link(""), local.clone());
        let parts = steps(&v);
        assert_eq!(parts[0], ("This computer".into(), &b""[..]));
        assert_eq!(parts[1], (plain(&local[..2]), &local[..3]));
        assert_eq!(parts.last().unwrap().1, local);
    }
}

#[test]
fn the_path_tracks_the_column_with_the_keys_and_leaves_the_preview_out() {
    let mut d = desk(&["/a/", "/a/b/", "/a/b/c"]);
    d.press("columns");
    d.key("a", Mods::default());
    d.until(|d| {
        d.x.view()
            .columns
            .get(1)
            .is_some_and(|rows| !rows.is_empty())
    });
    d.key("ArrowRight", Mods::default());
    assert_eq!(steps(d.x.view()).last().unwrap().1, b"/a");
    d.key("b", Mods::default());
    assert_eq!(d.chosen(), "b");
    d.key("ArrowLeft", Mods::default());
    assert_eq!(steps(d.x.view()).last().unwrap().1, b"/");
}

#[test]
fn the_path_bar_is_visible_for_old_settings_and_its_switch_survives_reopening() {
    let mut d = desk(&[]);
    let old = Common::from_words("none ~look:160:90:70:300:250:01011");
    assert!(!old.way_hidden && old.side_hidden && old.plain_dates && old.off[2]);
    assert_eq!(old.column, 300.);
    assert!(!d.common.way_hidden);
    let y = d.x.foot(&d.common);
    for hidden in [true, false] {
        d.press("more-menu");
        let label = if hidden {
            "Hide path bar"
        } else {
            "Show path bar"
        };
        assert!(
            d.x.menu
                .as_ref()
                .unwrap()
                .items
                .iter()
                .any(|(action, text, _)| action == "way" && text == label)
        );
        d.press("way");
        assert!(d.common.changed, "the window must save the change");
        let words = d.common.words();
        assert!(xiu_core::recent::is_kept(&words));
        d.common = Common::from_words(&words);
        assert_eq!(d.common.way_hidden, hidden);
        let extra = if hidden {
            super::super::pointer::LINE
        } else {
            0.
        };
        assert_eq!(d.x.foot(&d.common), y + extra);
    }
}

#[test]
fn a_secondary_click_shares_the_folder_commands_but_acts_on_the_step_instead_of_the_selection() {
    let mut d = desk(&["/a/", "/a/b/", "/a/b/selected/"]);
    d.x.go(b"/a/b".to_vec(), &mut d.common);
    d.until(|d| d.names() == ["selected"]);
    d.pick("selected");
    d.press("share-menu");
    let shared = d.x.menu.take().unwrap().items;
    for (part, path) in [("step:0:1", "/a"), ("step:0:2", "/a/b")] {
        for action in ["copy-way", "open-tab"] {
            let point = [160., d.x.foot(&d.common) + 12.];
            assert!(d.mouse(Event::Down { secondary: true }, point, Some(part), 10));
            assert!(d.mouse(Event::Up, point, Some(part), 20));
            let menu = d.x.menu.as_ref().unwrap();
            assert_eq!(menu.items.len(), 2);
            assert!(menu.items.iter().all(|line| shared.contains(line)));
            assert!(menu.items.iter().any(|(press, ..)| press == action));
            d.press(action);
            match d.x.wishes.pop().unwrap() {
                Wish::Tab(link, destination) if action == "open-tab" => {
                    assert!(link.same(&d.x.view().link));
                    assert_eq!(destination, path.as_bytes());
                }
                Wish::Clipboard(text) if action == "copy-way" => {
                    assert_eq!(text, format!("{ADDRESS}{path}"))
                }
                _ => panic!("wrong folder action"),
            }
            assert_eq!(d.chosen(), "selected");
            assert_eq!(d.x.view().path, b"/a/b");
        }
    }
}

#[test]
fn a_path_step_and_a_folder_row_share_drop_targets_refusals_and_conflict_questions() {
    let mut d = desk(&["/to/", "/to/a", "/to/in/", "/to/in/a"]);
    d.press("divide");
    d.until(|d| d.x.halves[1].view.state(b"/") == Some(&State::Ready));
    d.x.go(b"/to/in".to_vec(), &mut d.common);
    d.until(|d| d.names() == ["a"]);
    let point = [140., d.x.foot(&d.common) + 12.];
    let none = Mods::default();
    let file = b"/to/in/a".to_vec();
    d.x.begin_drag(d.x.view().link.clone(), vec![file], None, d.row(0), 0);
    let aim = |d: &mut Desk, press, mods| {
        d.x.pointer(Event::Move, point, Some(press), mods, 10, &mut d.common);
        let drag = d.x.mouse.drag.as_ref().unwrap();
        (drag.over.clone(), drag.act)
    };
    assert_eq!(aim(&mut d, "step:0:2", none).1, None, "already there");
    for (mods, expected) in [(none, Act::Move), (CTRL, Act::Copy)] {
        let row = aim(&mut d, "n:1:0:0", mods);
        let step = aim(&mut d, "step:0:1", mods);
        assert!(step == row);
        assert_eq!(step.1, Some(expected));
    }
    assert!(d.mouse(Event::Up, point, Some("step:0:1"), 20));
    d.until(|d| d.common.asks().is_some());
    assert_eq!(d.tree.file("/to/a").unwrap(), b"/to/a");
    let task = d.common.asks().unwrap();
    let answer = format!("job:{}:{}:both", task.id, task.job.state().asked);
    d.press(&answer);
    d.until(|d| d.common.tasks.is_empty());
    assert_eq!(d.tree.file("/to/a (2)").unwrap(), b"/to/in/a");
    assert_eq!(d.tree.file("/to/in/a").unwrap(), b"/to/in/a");
}

#[test]
fn what_is_dragged_lands_where_it_is_let_go_and_never_in_itself() {
    let mut d = desk(&["/f/", "/g/", "/a.txt"]);
    d.press("list");
    let from = |d: &mut Desk, at: usize| {
        let (point, press) = (d.row(at), format!("n:0:0:{at}"));
        d.mouse(Event::Down { secondary: false }, point, Some(&press), 0);
    };
    // Onto itself it does nothing.
    from(&mut d, 0);
    let point = d.row(0);
    d.mouse(Event::Move, [point[0] + 20., point[1]], Some("n:0:0:0"), 0);
    assert!(d.x.mouse.drag.as_ref().unwrap().act.is_none());
    d.mouse(Event::Up, point, Some("n:0:0:0"), 0);
    assert!(d.common.tasks.is_empty());
    // `Esc` ends it.
    from(&mut d, 2);
    let point = d.row(0);
    d.mouse(Event::Move, point, Some("n:0:0:0"), 0);
    assert_eq!(d.x.mouse.drag.as_ref().unwrap().act, Some(Act::Move));
    d.key("Escape", Mods::default());
    d.mouse(Event::Up, point, Some("n:0:0:0"), 0);
    assert!(d.common.tasks.is_empty());
    // With Ctrl it copies.
    from(&mut d, 2);
    let common = &mut d.common;
    d.x.pointer(Event::Move, point, Some("n:0:0:0"), CTRL, 0, common);
    assert_eq!(d.x.drag_words().as_deref(), Some("Copy one thing to f"));
    d.mouse(Event::Up, point, Some("n:0:0:0"), 0);
    d.until(|d| d.common.tasks.is_empty());
    assert_eq!(d.tree.paths(), ["/a.txt", "/f", "/f/a.txt", "/g"]);
    // And without a key it moves within one place.
    from(&mut d, 2);
    let point = d.row(1);
    d.mouse(Event::Move, point, Some("n:0:0:1"), 0);
    d.mouse(Event::Up, point, Some("n:0:0:1"), 0);
    d.until(|d| d.common.tasks.is_empty() && d.names().len() == 2);
    assert_eq!(d.tree.paths(), ["/f", "/f/a.txt", "/g", "/g/a.txt"]);
}

#[test]
fn a_folder_under_what_is_dragged_opens_after_a_moment() {
    let mut d = desk(&["/f/", "/f/deep/", "/a.txt"]);
    d.press("list");
    let point = d.row(1);
    d.mouse(Event::Down { secondary: false }, point, Some("n:0:0:1"), 0);
    let point = d.row(0);
    d.mouse(Event::Move, point, Some("n:0:0:0"), 10);
    let due = d.x.due().unwrap();
    d.x.tick(due - 1, &mut d.common);
    assert_eq!(d.x.view().path, b"/");
    d.x.tick(due, &mut d.common);
    assert_eq!(d.x.view().path, b"/f");
    d.until(|d| d.names() == ["deep"]);
    d.mouse(Event::Move, point, Some("n:0:0:0"), due + 1);
    d.mouse(Event::Up, point, Some("n:0:0:0"), due + 1);
    d.until(|d| d.common.tasks.is_empty());
    assert_eq!(d.tree.paths(), ["/f", "/f/deep", "/f/deep/a.txt"]);
}

#[test]
fn folders_are_kept_at_the_side_in_the_order_of_the_hand() {
    let mut d = desk(&["/f/", "/g/", "/a.txt"]);
    for name in ["f", "g"] {
        d.pick(name);
        d.press("favourite");
    }
    let names = |d: &Desk| -> Vec<String> {
        let all = d.common.favourites.iter();
        all.map(|p| p.name.clone()).collect()
    };
    assert_eq!(names(&d), ["f", "g"]);
    assert!(d.common.changed);
    let top = |at: f32| [20., TOOLS + super::super::pointer::LINE + ROW * at];
    d.mouse(Event::Down { secondary: false }, top(1.5), Some("fav:1"), 0);
    d.mouse(Event::Move, top(0.1), Some("fav:0"), 0);
    let over = d.x.mouse.drag.as_ref().unwrap().over.clone();
    assert!(over == Some(Target::Side(0)));
    d.mouse(Event::Up, top(0.1), Some("fav:0"), 0);
    assert_eq!(names(&d), ["g", "f"]);
    // Dragged off, it goes. The folder itself stays.
    d.mouse(Event::Down { secondary: false }, top(0.5), Some("fav:0"), 0);
    d.mouse(Event::Move, [500., 300.], Some("g:0:0"), 0);
    d.mouse(Event::Up, [500., 300.], Some("g:0:0"), 0);
    assert_eq!(names(&d), ["f"]);
    assert_eq!(d.tree.paths().len(), 3);
}

#[test]
fn the_frame_of_the_mouse_chooses_what_it_touches() {
    let mut d = desk(&["/a.txt", "/b.txt", "/c.txt", "/d.txt"]);
    d.press("list");
    let below = [SIDE + 300., TOOLS + ROW * 9.];
    d.mouse(Event::Down { secondary: false }, below, Some("g:0:0"), 0);
    let up = d.row(2);
    d.mouse(Event::Move, up, Some("n:0:0:2"), 0);
    let picked = d.x.view().picked();
    let names: Vec<_> = picked.iter().map(|i| plain(i.name())).collect();
    assert_eq!(names, ["c.txt", "d.txt"]);
    d.mouse(Event::Up, up, Some("n:0:0:2"), 0);
    assert!(d.x.mouse.frame.is_none());
}

#[test]
fn columns_open_to_the_right_and_a_triangle_in_place() {
    let mut d = desk(&["/f/", "/f/in/", "/f/in/deep.txt", "/z.txt"]);
    d.press("columns");
    d.pick("f");
    d.x.after_move(&mut d.common);
    d.until(|d| d.x.view().columns.len() == 2 && !d.x.view().columns[1].is_empty());
    assert!(d.key("ArrowRight", Mods::default()));
    assert_eq!(d.x.view().active, 1);
    d.until(|d| d.x.view().columns.len() == 3 && !d.x.view().columns[2].is_empty());
    assert!(d.key("ArrowLeft", Mods::default()));
    assert_eq!((d.x.view().active, d.x.view().cursor), (0, 0));
    d.press("list");
    d.pick("f");
    assert!(d.key("ArrowRight", Mods::default()));
    d.until(|d| d.names() == ["f", "in", "z.txt"]);
    assert!(d.key("ArrowLeft", Mods::default()));
    assert_eq!(d.names(), ["f", "z.txt"]);
}

#[test]
fn typing_starts_at_the_first_visible_match_in_display_order_and_narrows_for_one_second() {
    let mut d = desk(&["/bag", "/boat", "/book", "/apple", "/orange"]);
    d.press("by-name");
    d.pick("boat");
    let none = Mods::default();
    assert!(d.key_at("B", none, 20));
    assert_eq!(d.chosen(), "book");
    assert!(d.key_at("o", none, 850));
    assert_eq!(d.chosen(), "book");
    assert!(d.key_at("a", none, 1700));
    assert_eq!(d.chosen(), "boat", "the interval is from the last letter");
    assert!(d.key_at("o", none, 2701));
    assert_eq!(d.chosen(), "orange", "a pause begins a new prefix");
}

#[test]
fn repeating_one_letter_cycles_and_wraps_then_a_different_letter_narrows() {
    let mut d = desk(&["/ant", "/bee", "/bird", "/cat"]);
    for (ms, key, expected) in [
        (0, "b", "bee"),
        (80, "B", "bird"),
        (160, "b", "bee"),
        (240, "i", "bird"),
    ] {
        assert!(d.key_at(key, Mods::default(), ms));
        assert_eq!(d.chosen(), expected);
    }
}

#[test]
fn sorting_and_typing_ignore_case_and_both_spellings_of_an_accent() {
    let mut d = desk(&["/Éclair", "/E\u{301}té", "/Zoo"]);
    assert_eq!(d.names(), ["Éclair", "E\u{301}té", "Zoo"]);
    d.pick("Zoo");
    assert!(d.key("e", Mods::default()));
    assert_eq!(d.chosen(), "Éclair");
    assert!(d.key("T", Mods::default()));
    assert_eq!(d.chosen(), "E\u{301}té");
    assert!(d.key_at("ź", Mods::default(), 1500));
    assert_eq!(d.chosen(), "Zoo");
}

#[test]
fn a_blank_continues_the_name_but_after_a_pause_it_opens_the_preview() {
    let mut d = desk(&["/a", "/a box", "/a cat"]);
    let none = Mods::default();
    for key in ["a", " ", "c"] {
        assert!(d.key(key, none));
        assert!(!d.x.large);
    }
    assert_eq!(d.chosen(), "a cat");
    assert!(d.key_at("Space", none, 1100));
    assert!(d.x.large);
    d.key_at("a", none, 1200);
    assert_eq!(d.chosen(), "a cat", "a preview owns its letters");
}

#[test]
fn escape_forgets_the_prefix_and_editing_a_name_or_using_a_menu_never_jumps() {
    let mut d = desk(&["/ab", "/beta", "/cat"]);
    let none = Mods::default();
    assert!(d.key("a", none));
    assert!(d.key("Escape", none));
    assert!(d.key("b", none));
    assert_eq!(d.chosen(), "beta");
    d.press("rename");
    assert_eq!(d.x.focus, "name");
    assert!(!d.key_at("c", none, 2000));
    assert_eq!(d.chosen(), "beta");
    d.key("Escape", none);
    d.press("more-menu");
    d.key_at("c", none, 4000);
    assert_eq!(d.chosen(), "beta");
    assert!(d.x.menu.is_some());
}

#[test]
fn shortcuts_other_controls_and_names_hidden_by_the_view_are_skipped() {
    let mut d = desk(&["/.secret", "/ab", "/ac", "/blue"]);
    d.pick("ac");
    assert!(!d.key("b", CTRL));
    assert!(!d.key(
        "b",
        Mods {
            alt: true,
            ..Mods::default()
        }
    ));
    d.x.focus = "b-side".into();
    assert!(!d.key("b", Mods::default()));
    d.x.focus.clear();
    d.key(".", Mods::default());
    assert_eq!(d.chosen(), "ac");
    d.x.fields.insert("filter", "c".into());
    d.x.follow_filter();
    d.x.view_mut().chosen.clear();
    d.key_at("a", Mods::default(), 1500);
    assert_eq!(d.chosen(), "ac");
}

#[test]
fn typing_reveals_an_offscreen_row_in_each_look_and_updates_the_gallery() {
    let mut d = desk(&["/z.bin"]);
    for n in 0..500 {
        d.tree.put(&format!("/a{n}"), b"");
    }
    d.press("reload");
    d.until(|d| d.x.view().rows().len() == 501);
    for look in ["icons", "list", "columns", "gallery"] {
        d.press(look);
        d.x.view_mut().pick(0);
        d.x.scrolls.clear();
        d.x.reveals = false;
        assert!(!d.x.drawn(0, 0, &d.common).contains(&500));
        assert!(d.key("z", Mods::default()));
        assert_eq!(d.chosen(), "z.bin", "{look}");
        assert!(d.x.reveals, "{look}");
        d.x.reveal_in(&d.common);
        let row = d.x.place(0, 500, &d.common);
        let body = d.x.body(0, 0, &d.common);
        let [x, y] = d.x.scroll(&d.x.part(0, 0));
        if look == "gallery" {
            assert!(row.x >= x && row.x + row.w <= x + body.w);
        }
        assert!(row.y >= y && row.y + row.h <= y + body.h, "{look}");
        assert!(d.x.drawn(0, 0, &d.common).contains(&500), "{look}");
    }
    assert_eq!(d.x.peek.as_ref().unwrap().0.name(), b"z.bin");
}

#[test]
fn names_are_found_below_and_by_their_first_letters() {
    let mut d = desk(&["/f/", "/f/plan.txt", "/plum.txt", "/z.txt"]);
    assert!(d.key("p", Mods::default()));
    assert_eq!(d.x.view().at_cursor().unwrap().name(), b"plum.txt");
    d.x.fields.insert("filter", "pl".into());
    d.x.follow_filter();
    assert_eq!(d.names(), ["plum.txt"]);
    d.press("seek");
    d.until(|d| {
        d.x.view()
            .search
            .as_ref()
            .is_some_and(|s| s.found.state == State::Ready)
    });
    let mut found = d.names();
    found.sort();
    assert_eq!(found, ["f/plan.txt", "plum.txt"]);
    d.press("end-seek");
    assert_eq!(d.names(), ["f", "plum.txt", "z.txt"]);
}

#[test]
fn a_typed_way_is_whole_and_has_no_steps_back() {
    let mut d = desk(&["/f/", "/f/in.txt"]);
    for bad in ["f", "/f/../..", "/./f"] {
        d.press("ask-way");
        d.x.fields.insert("path", bad.into());
        d.press("path-go");
        assert!(d.x.wrong.is_some(), "{bad}");
        assert_eq!(d.x.view().path, b"/");
    }
    d.x.fields.insert("path", format!("{ADDRESS}/f/"));
    d.press("path-go");
    d.until(|d| d.names() == ["in.txt"]);
    assert_eq!(
        address(&d.x.view().link, &d.x.view().path),
        format!("{ADDRESS}/f")
    );
}

#[test]
fn only_the_pane_with_the_keys_paints_its_selection_in_the_accent() {
    let mut d = desk(&["/file.txt"]);
    d.pick("file.txt");
    d.press("divide");
    assert!(d.x.pane_focused(0));
    assert!(!d.x.pane_focused(1));
    d.x.focus = "filter".into();
    assert!(!d.x.pane_focused(0));
    d.x.focus = "r-0-0-0".into();
    assert!(d.x.pane_focused(0));
    d.x.window_focused = false;
    assert!(!d.x.pane_focused(0));
    assert_eq!(d.chosen(), "file.txt");
}

#[test]
fn two_folders_stand_beside_each_other_and_things_go_across() {
    let mut d = desk(&["/f/", "/a.txt"]);
    d.press("divide");
    d.until(|d| d.x.halves[1].view.state(b"/") == Some(&State::Ready));
    d.x.take_front(1, 0, &mut d.common);
    d.x.go(b"/f".to_vec(), &mut d.common);
    d.x.take_front(0, 0, &mut d.common);
    d.pick("a.txt");
    d.press("across");
    d.until(|d| d.x.halves[1].view.rows().len() == 1);
    assert_eq!(d.tree.paths(), ["/a.txt", "/f", "/f/a.txt"]);
    d.press("divide");
    assert_eq!(
        (d.x.halves.len(), d.x.view().path.as_slice()),
        (1, &b"/"[..])
    );
}

fn searched(d: &Desk) -> bool {
    let search = d.x.view().search.as_ref();
    search.is_some_and(|s| s.found.state == State::Ready)
}

fn menu_presses(d: &Desk) -> Vec<String> {
    let menu = d.x.menu.as_ref().unwrap();
    menu.items.iter().map(|(press, ..)| press.clone()).collect()
}

#[test]
fn groups_stand_under_headings_and_the_keys_and_the_frame_go_by_where_things_stand() {
    use super::super::pointer::HEAD;
    let mut d = desk(&["/d/", "/b.png", "/a.txt", "/c.txt", "/e.png"]);
    d.x.size = [960., 540.];
    d.press("group-kind");
    assert_eq!(d.names(), ["d", "b.png", "e.png", "a.txt", "c.txt"]);
    let heads = [(0, "Folders"), (1, "Pictures"), (3, "Texts")];
    assert_eq!(d.x.view().heads_of(0), heads);
    assert_eq!(
        d.common.manner_of(ADDRESS, b"/").unwrap().group,
        Group::Kind
    );
    // A row stands below the headings before it, and all that is in sight is drawn.
    let y = |d: &Desk, at| d.x.place(0, at, &d.common).y;
    assert_eq!(
        [y(&d, 0), y(&d, 1), y(&d, 4)],
        [HEAD, ROW + 2. * HEAD, 4. * ROW + 3. * HEAD]
    );
    assert_eq!(d.x.head_place(0, 0, 2, &d.common).y, 3. * ROW + 2. * HEAD);
    assert_eq!(d.x.drawn(0, 0, &d.common), 0..5);
    // The order that was chosen holds in each group, and no folder opens in its place.
    d.press("by-name");
    assert_eq!(d.names(), ["d", "e.png", "b.png", "c.txt", "a.txt"]);
    d.press("by-name");
    d.x.fold(0, &mut d.common);
    assert!(d.x.view().open.is_empty());
    assert!(!d.tree.get().asked.contains(&"list /d".to_owned()));
    // A click on a row under a heading is a click on that row.
    d.x.view_mut().chosen.clear();
    let (point, press) = ([SIDE + 60., 0.], "n:0:0:3");
    assert!(d.mouse(Event::Down { secondary: false }, point, Some(press), 0));
    assert!(d.mouse(Event::Up, point, Some(press), 0));
    assert_eq!(d.chosen(), "a.txt");

    // Icons: each group begins a line of its own, and up and down go to the line that is seen there.
    d.press("icons");
    let [w, h] = d.x.cell(0);
    let at = |d: &Desk, at| {
        let place = d.x.place(0, at, &d.common);
        [place.x, place.y]
    };
    assert_eq!(at(&d, 0), [0., HEAD]);
    assert_eq!(at(&d, 2), [w, h + 2. * HEAD]);
    assert_eq!(at(&d, 3), [0., 2. * h + 3. * HEAD]);
    d.pick("e.png");
    assert!(d.key("ArrowDown", Mods::default()));
    assert_eq!(d.chosen(), "c.txt");
    assert!(d.key("ArrowUp", Mods::default()));
    assert_eq!(d.chosen(), "e.png");
    assert!(d.key("ArrowUp", Mods::default()));
    assert_eq!(d.chosen(), "d");
    assert!(d.key("ArrowUp", Mods::default()));
    assert_eq!(d.chosen(), "d");
    d.pick("c.txt");
    assert!(d.key("ArrowDown", Mods::default()));
    assert_eq!(d.chosen(), "c.txt");
    // The frame of the mouse takes what it touches where it stands: the two pictures, and no text.
    let body = d.x.body(0, 0, &d.common);
    let from = [body.x + 2. * w + 20., body.y + h + 2. * HEAD + 10.];
    let to = [body.x + 10., from[1] + 20.];
    assert!(d.mouse(Event::Down { secondary: false }, from, Some("g:0:0"), 0));
    assert!(d.mouse(Event::Move, to, None, 0));
    assert!(d.mouse(Event::Up, to, None, 0));
    let picked = d.x.view().picked();
    let mut framed: Vec<_> = picked.iter().map(|i| plain(i.name())).collect();
    framed.sort();
    assert_eq!(framed, ["b.png", "e.png"]);

    // By date it is the day of this place that counts, and by size what the place told.
    d.press("list");
    let time = d.tree.get().time;
    (d.x.view_mut().now, d.x.view_mut().offset) = (time + 3 * 86_400, Some(0));
    d.press("group-time");
    assert_eq!(d.x.view().heads_of(0), [(0, "The last 7 days")]);
    d.press("group-size");
    assert_eq!(
        d.x.view().heads_of(0),
        [(0, "Up to 100 KB"), (4, "No size told")]
    );
    assert_eq!(d.names()[4], "d");
    d.press("group-none");
    assert!(d.x.view().heads_of(0).is_empty());
    assert_eq!(d.names(), ["d", "a.txt", "b.png", "c.txt", "e.png"]);
    assert_eq!(y(&d, 4), 4. * ROW);
    // Where each folder has a column, each column has its own headings.
    d.press("columns");
    d.press("group-kind");
    d.pick("d");
    d.x.after_move(&mut d.common);
    d.until(|d| d.x.view().columns.len() == 2);
    assert_eq!(d.x.view().heads_of(0).len(), 3);
    assert!(d.x.view().heads_of(1).is_empty());
}

#[test]
fn many_get_new_names_at_once_and_one_undo_gives_all_of_them_back() {
    let mut d = desk(&["/a 1.txt", "/a 2.txt", "/b.txt", "/d.x/"]);
    assert_eq!(d.names(), ["d.x", "a 1.txt", "a 2.txt", "b.txt"]);
    let renames = |d: &Desk| {
        let asked = d.tree.get().asked.clone();
        asked.iter().filter(|a| a.starts_with("rename")).count()
    };
    let ask = |d: &mut Desk, rows: std::ops::Range<usize>, typed: &[(&'static str, &str)]| {
        d.x.ask = None;
        d.x.view_mut().choose(rows);
        d.press("rename");
        assert!(matches!(d.x.ask, Some(Ask::Names(_))), "{:?}", d.x.ask);
        assert_eq!(d.x.focus, "find");
        for (id, words) in typed {
            d.x.fields.insert(id, (*words).to_owned());
        }
        d.press("names-go");
    };
    // What cannot be is said, and then no name at all is changed.
    let two = "Two of them would be called";
    for (rows, typed, why) in [
        (1..3, vec![], "No name would change"),
        (1..3, vec![("find", "a 1"), ("put", "a 2")], two),
        (
            1..3,
            vec![("find", "a 1"), ("put", "b")],
            "b.txt is there already",
        ),
        (1..3, vec![("after", "/y")], "leads out of the folder"),
        (1..4, vec![("find", "b"), ("put", "a 1")], two),
        (1..3, vec![("find", "1"), ("put", "2"), ("after", "")], two),
    ] {
        ask(&mut d, rows, &typed);
        let wrong = d.x.wrong.clone().unwrap_or_default();
        assert!(wrong.contains(why), "{why}: {wrong}");
        assert!(d.x.ask.is_some());
        assert_eq!(renames(&d), 0, "{why}");
    }
    // Replaced, put before and after: the ending stays, and a folder has none.
    let typed = [
        ("find", "a"),
        ("put", "photo"),
        ("before", "x-"),
        ("after", "!"),
    ];
    ask(&mut d, 0..3, &typed);
    assert!(d.x.ask.is_none() && d.x.wrong.is_none());
    d.until(|d| d.names().contains(&"x-photo 2!.txt".to_owned()));
    assert_eq!(
        d.tree.paths(),
        ["/b.txt", "/x-d.x!", "/x-photo 1!.txt", "/x-photo 2!.txt"]
    );
    let told = d.x.message.clone().unwrap();
    assert!(told.starts_with("3 have new names"), "{told}");
    d.press("undo");
    d.until(|d| d.names() == ["d.x", "a 1.txt", "a 2.txt", "b.txt"]);
    assert_eq!(d.tree.paths(), ["/a 1.txt", "/a 2.txt", "/b.txt", "/d.x"]);
    // One name with numbers, in the order in which they are seen.
    ask(&mut d, 1..4, &[("base", "Holiday")]);
    d.until(|d| d.names().contains(&"Holiday 3.txt".to_owned()));
    assert_eq!(
        d.tree.paths(),
        ["/Holiday 1.txt", "/Holiday 2.txt", "/Holiday 3.txt", "/d.x"]
    );
    assert_eq!(d.tree.file("/Holiday 3.txt").unwrap(), b"/b.txt");
    // When the place refuses one in the middle, those before it keep their new names and can be undone.
    d.until(|d| d.names().len() == 4);
    d.tree.put("/Trip 2.txt", b"not in the list yet");
    d.x.view_mut().choose(1..4);
    d.press("rename");
    d.x.fields.insert("base", "Trip".into());
    d.press("names-go");
    d.until(|d| d.x.message.is_some());
    let words = d.x.message.clone().unwrap();
    assert!(words.contains("After 1 new names it ended"), "{words}");
    assert!(d.tree.file("/Trip 1.txt").is_some() && d.tree.file("/Holiday 3.txt").is_some());
    d.press("undo");
    d.until(|d| d.tree.file("/Holiday 1.txt").is_some());
    d.until(|d| d.names().contains(&"Holiday 1.txt".to_owned()));

    // A share has the names of Windows: letters large and small are one name, and some names cannot be.
    let fields = |typed: &[(&'static str, &str)]| -> HashMap<&'static str, String> {
        let typed = typed.iter().map(|(id, words)| (*id, (*words).to_owned()));
        typed.collect()
    };
    let rows = d.x.view().rows().iter();
    let items: Vec<_> = rows.map(|row| row.item.clone()).collect();
    let named: Vec<_> = items.iter().map(|item| plain(item.name())).collect();
    assert_eq!(named[1..3], ["Holiday 1.txt", "Holiday 2.txt"]);
    let upper = fields(&[("find", "Holiday"), ("put", "HOLIDAY")]);
    assert_eq!(new_names(&items[1..3], &upper, true).unwrap().len(), 2);
    let clash = fields(&[("find", "Holiday 1"), ("put", "holiday 2")]);
    assert!(new_names(&items[1..3], &clash, true).is_err());
    assert!(new_names(&items[1..3], &clash, false).is_ok());
    let colon = fields(&[("after", ":")]);
    assert!(new_names(&items[1..2], &colon, true).is_err());
    assert!(new_names(&items[1..2], &colon, false).is_ok());
    // More than can be looked over are not begun.
    let many: Vec<String> = (0..RENAMED + 1).map(|n| format!("/f{n}")).collect();
    let many: Vec<&str> = many.iter().map(String::as_str).collect();
    let mut d = desk(&many);
    d.press("all");
    d.press("rename");
    let told = d.x.message.clone().unwrap_or_default();
    assert!(d.x.ask.is_none() && told.contains("Choose fewer"), "{told}");
}

#[test]
fn a_search_takes_a_kind_a_size_and_a_date_and_can_be_kept_at_the_side() {
    let mut d = desk(&["/d/", "/d/deep.png", "/a.png", "/b.txt", "/large.txt"]);
    d.tree.put("/large.txt", &[b'x'; 5000]);
    d.press("reload");
    let large = |row: &Row| row.item.entry.size == Some(5000);
    d.until(|d| d.x.view().rows().iter().any(large));
    // While it is typed it is this folder alone.
    for (typed, names) in [
        ("kind:text", vec!["b.txt", "large.txt"]),
        ("kind:text size>1kb", vec!["large.txt"]),
        ("kind:folder", vec!["d"]),
        ("ending:png", vec!["a.png"]),
        ("kind:nothing", vec![]),
        ("", vec!["d", "a.png", "b.txt", "large.txt"]),
    ] {
        d.x.fields.insert("filter", typed.into());
        d.x.follow_filter();
        assert_eq!(d.names(), names, "{typed}");
    }
    // With Enter it is all below, too. A condition alone is enough.
    d.x.fields.insert("filter", "kind:picture".into());
    d.x.follow_filter();
    d.press("seek");
    d.until(searched);
    assert_eq!(d.names(), ["a.png", "d/deep.png"]);

    d.press("more-menu");
    assert!(menu_presses(&d).contains(&"keep-search".to_owned()));
    d.press("keep-search");
    let kept = KeptSearch {
        address: ADDRESS.into(),
        path: b"/".to_vec(),
        words: "kind:picture".into(),
    };
    assert_eq!(d.common.searches, std::slice::from_ref(&kept));
    assert!(d.common.changed);
    d.press("keep-search");
    assert_eq!(d.common.searches.len(), 1, "one search is kept once");
    // It is kept with the favourites, and comes back as it was.
    let words = d.common.words();
    assert!(xiu_core::recent::is_kept(&words), "{words}");
    assert_eq!(
        Common::from_words(&words).searches,
        std::slice::from_ref(&kept)
    );
    // From another folder of the place it is done again where it was done.
    d.press("end-seek");
    d.x.go(b"/d".to_vec(), &mut d.common);
    d.until(|d| d.names() == ["deep.png"]);
    d.press("sea:0");
    d.until(searched);
    assert_eq!(d.x.view().path, b"/");
    assert_eq!(d.names(), ["a.png", "d/deep.png"]);
    assert_eq!(d.x.fields["filter"], "kind:picture");
    d.press("more-menu");
    assert!(menu_presses(&d).contains(&"forget-search".to_owned()));
    d.press("close-menu");
    // One of another place is not done here, and the line says where it belongs.
    d.common.searches.push(KeptSearch {
        address: "sftp://bob@other.test".into(),
        ..kept
    });
    d.press("sea:1");
    let told = d.x.message.clone().unwrap();
    assert!(told.contains("sftp://bob@other.test"), "{told}");
    assert_eq!(d.x.view().link.at.address, ADDRESS);
    d.press("forget-search:1");
    d.press("forget-search");
    assert!(d.common.searches.is_empty());
    d.press("end-seek");
    d.press("keep-search");
    assert!(d.common.searches.is_empty() && d.x.focus == "filter");
    for n in 0..SEARCHES + 1 {
        d.x.view_mut().filter = format!("words {n}");
        d.press("keep-search");
    }
    assert_eq!(d.common.searches.len(), SEARCHES);
    assert!(d.x.message.as_deref().unwrap().contains("Forget one"));
    assert!(xiu_core::recent::is_kept(&d.common.words()));
    d.x.view_mut().filter.clear();

    // The form writes the same words, and says what it cannot read.
    d.press("ask-seek");
    assert_eq!(d.x.ask, Some(Ask::Seek));
    assert_eq!(d.x.focus, "words");
    for (id, typed, why) in [
        ("kind", "cat", "A kind is one of"),
        ("larger", "big", "A size is written like"),
        ("newer", "soon", "Type a number of days"),
    ] {
        d.x.fields.insert(id, typed.into());
        d.press("seek-go");
        assert!(d.x.wrong.as_deref().unwrap().contains(why), "{why}");
        assert_eq!((d.x.ask.clone(), d.x.focus.as_str()), (Some(Ask::Seek), id));
        d.x.fields.insert(id, String::new());
    }
    d.press("seek-go");
    assert!(d.x.wrong.as_deref().unwrap().contains("at least one"));
    for (id, typed) in [
        ("words", "a"),
        ("kind", " Text "),
        ("ending", ".TXT"),
        ("larger", "1 KB"),
        ("newer", "100000"),
    ] {
        d.x.fields.insert(id, typed.into());
    }
    d.press("seek-go");
    assert_eq!(
        d.x.fields["filter"],
        "a kind:text ending:txt size>1kb changed<100000d"
    );
    assert!(d.x.ask.is_none());
    d.until(searched);
    assert_eq!(d.names(), ["large.txt"]);
}

#[test]
fn what_is_packed_and_unpacked_in_a_folder_is_seen_there() {
    let mut d = desk(&["/a.txt", "/d/", "/d/b.txt"]);
    d.x.open_menu([300., 300.], &d.common);
    assert!(!menu_presses(&d).contains(&"zip".to_owned()));
    d.press("zip");
    assert_eq!(d.x.message.as_deref(), Some("Choose what to pack first."));
    d.press("all");
    d.x.open_menu([300., 300.], &d.common);
    let lines = menu_presses(&d);
    assert!(lines.contains(&"zip".to_owned()) && !lines.contains(&"unzip".to_owned()));
    d.press("zip");
    d.until(|d| d.common.tasks.is_empty() && d.names().contains(&"Archive.zip".to_owned()));
    d.pick("a.txt");
    d.press("unzip");
    assert_eq!(d.x.message.as_deref(), Some("Choose a zip archive first."));
    d.pick("Archive.zip");
    d.x.open_menu([300., 300.], &d.common);
    assert!(menu_presses(&d).contains(&"unzip".to_owned()));
    d.press("unzip");
    d.until(|d| d.common.tasks.is_empty() && d.names().contains(&"Archive".to_owned()));
    assert_eq!(d.tree.file("/Archive/d/b.txt").unwrap(), b"/d/b.txt");
    assert_eq!(d.tree.file("/Archive/a.txt").unwrap(), b"/a.txt");
}

#[test]
fn each_view_has_its_choices_and_what_a_place_does_not_tell_has_no_column() {
    use super::super::pointer::{FACT, INFO};
    let mut d = desk(&["/a.txt", "/d/"]);
    d.x.size = [960., 540.];
    let presses = |d: &mut Desk, menu: &str| -> Vec<String> {
        d.press(menu);
        let menu = d.x.menu.take().unwrap();
        menu.items.into_iter().map(|(press, ..)| press).collect()
    };
    let own = ["head-rights", "icon-facts", "column-facts", "strip-names"];
    for (look, mine) in ["list", "icons", "columns", "gallery"].into_iter().zip(own) {
        d.press(look);
        let all = presses(&mut d, "view-menu");
        for other in own {
            assert_eq!(all.contains(&other.to_owned()), other == mine, "{look}");
        }
        assert!(all.contains(&"group-menu".to_owned()) && all.contains(&"info".to_owned()));
    }
    assert_eq!(presses(&mut d, "group-menu").len(), 4);
    assert!(d.key("j", CTRL) && d.x.menu.take().is_some());
    // What is known of it has its room at the right, and gives it back.
    d.press("list");
    let wide = d.x.area(0, &d.common).w;
    assert!(d.key("i", CTRL));
    assert!(d.common.info && d.common.changed);
    assert_eq!(d.x.area(0, &d.common).w, wide - INFO);
    // A narrow window keeps its room for the folder, and says why when somebody asks for the side.
    d.x.size[0] = 700.;
    assert_eq!(d.x.area(0, &d.common).w, 700. - SIDE);
    d.press("info");
    assert!(!d.common.info && d.x.message.is_none());
    d.press("info");
    let told = d.x.message.clone().unwrap_or_default();
    assert!(!d.common.info && told.contains("too narrow"), "{told}");
    d.x.size[0] = 960.;
    // The line under an icon makes its room higher, and only there.
    d.press("icons");
    let high = d.x.place(0, 0, &d.common).h;
    d.press("icon-facts");
    assert_eq!(d.x.place(0, 0, &d.common).h, high + FACT);
    d.press("gallery");
    assert_eq!(d.x.place(0, 0, &d.common).h, high);
    d.press("list");
    for (press, at) in [("head-rights", 0), ("head-ending", 1)] {
        d.press(press);
        assert!(d.common.more[at], "{press}");
    }
    let kept = Common::from_words(&d.common.words());
    assert_eq!(
        (kept.more, kept.icon_facts, kept.info),
        ([true; 2], true, false)
    );
    // A place that tells no rights has no column for them, and says so.
    let tree = Tree::new(&[]);
    tree.get().lies = vec![Entry {
        name: b"bare".to_vec(),
        kind: Kind::File,
        size: None,
        time: None,
        rights: None,
        hidden: false,
    }];
    let mut common = Common::new(Vec::new());
    let link = tree.link("ftp://example.test");
    let x = Explorer::new(link, b"/".to_vec(), &mut common, Arc::new(|| {}));
    let mut d = Desk { x, common, tree };
    d.until(|d| d.names() == ["bare"]);
    d.press("head-rights");
    assert!(!d.common.more[0]);
    assert_eq!(
        d.x.message.as_deref(),
        Some("This place tells no rights of what is here.")
    );
    d.press("by-ending");
    assert_eq!(d.x.view().how.by, By::Ending);
}

#[test]
fn what_lies_in_a_chosen_folder_goes_with_it_and_gets_no_name_of_its_own() {
    let all: HashSet<Vec<u8>> = ["/p/xa", "/p/xa/in/xb", "/p/xab"]
        .map(|path| path.as_bytes().to_vec())
        .into();
    assert!(below(b"/p/xa/in/xb", &all));
    assert!(!below(b"/p/xa", &all), "not in itself");
    assert!(!below(b"/p/xab", &all), "not in one that begins alike");
    assert!(!below(b"/", &all));
    // Found by a search, a folder and a file in it are chosen together: no name is given, and the form says why.
    let entry = |name: &str, kind| Entry {
        name: name.into(),
        kind,
        size: None,
        time: None,
        rights: None,
        hidden: false,
    };
    let item = |path: &str, kind| {
        let name = path.rsplit('/').next().unwrap();
        Arc::new(Item {
            path: path.into(),
            entry: entry(name, kind),
            way: None,
        })
    };
    let items = [
        item("/p/xa", Kind::Folder),
        item("/p/xa/xb.txt", Kind::File),
    ];
    let fields = HashMap::from([("before", "new ".to_owned())]);
    let why = new_names(&items, &fields, false).unwrap_err();
    assert!(
        why.contains("xb.txt is in a folder that is chosen"),
        "{why}"
    );
    assert_eq!(new_names(&items[..1], &fields, false).unwrap().len(), 1);
    // A name that another of them still has is free only later, and later is not sure: none gets a name.
    let items = [item("/p/a.txt", Kind::File), item("/p/xa.txt", Kind::File)];
    let fields = HashMap::from([("before", "x".to_owned())]);
    let why = new_names(&items, &fields, false).unwrap_err();
    assert!(why.contains("xa.txt is the name of another"), "{why}");

    // A folder that stands open in its place closes under headings: what is in it belongs to other groups.
    let mut d = desk(&["/d/", "/d/in.txt", "/a.txt"]);
    d.x.fold(0, &mut d.common);
    d.until(|d| d.names() == ["d", "in.txt", "a.txt"]);
    d.press("group-kind");
    assert_eq!(d.names(), ["d", "a.txt"]);
}
