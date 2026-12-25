//! A scripted peer. Each read and write transfers just one byte.
#[path = "range_tests.rs"]
mod range_tests;
use super::super::{
    Change, Event,
    surface_tests::{BOTH, NONE, Ui, feed, named, press, root, show, tree},
    tree::{Action, Role},
};
use super::*;
use map::{App, ROOT, path};
use std::{cell::RefCell, collections::VecDeque, io::ErrorKind, rc::Rc};
use wire::{BUS, Bytes, Message, PROPS};

const NAME: &str = ":1.28";
const OTHER: &str = ":1.7";
const ACCESS: &str = "org.a11y.atspi.Accessible";
const TEXT: &str = "org.a11y.atspi.Text";
const COMPONENT: &str = "org.a11y.atspi.Component";
const SELECT: &str = "org.a11y.atspi.Selection";
const ACTION: &str = "org.a11y.atspi.Action";
const HELLO: &[u8] = b"\0AUTH EXTERNAL 31303030\r\nBEGIN\r\n";

#[derive(Default)]
struct Pair {
    input: VecDeque<u8>,
    output: Rc<RefCell<Vec<u8>>>,
    blocked: bool,
}
impl Read for Pair {
    fn read(&mut self, b: &mut [u8]) -> Result<usize> {
        if b.is_empty() || self.input.is_empty() {
            return Ok(0);
        }
        b[0] = self.input.pop_front().unwrap();
        Ok(1)
    }
}
impl Write for Pair {
    fn write(&mut self, b: &[u8]) -> Result<usize> {
        if self.blocked {
            return Err(ErrorKind::TimedOut.into());
        }
        self.output.borrow_mut().push(b[0]);
        Ok(1)
    }
    fn flush(&mut self) -> Result<()> {
        Ok(())
    }
}
impl Transport for Pair {
    fn begin(&mut self) {}
}
impl Pair {
    fn queue(&mut self, m: Message) {
        m.send(&mut self.input, 53).unwrap()
    }
    fn new() -> Self {
        let mut pair = Self::default();
        pair.input
            .extend(b"OK 0123456789abcdef0123456789abcdef\r\n");
        let mut m = reply(1, BUS, "s");
        m.body.string(NAME);
        pair.queue(m);
        pair
    }
}
fn reply(serial: u32, sender: &str, sig: &str) -> Message {
    let mut q = Message::default();
    q.sender = NAME.into();
    q.serial = serial;
    let mut m = q.answer(sig);
    m.sender = sender.into();
    m
}
fn call(path: &str, iface: &str, method: &str, sig: &str) -> Message {
    let mut m = Message::call(NAME, path, iface, method, sig);
    m.sender = OTHER.into();
    m
}
fn round(m: &Message) -> Message {
    let mut p = Pair::default();
    m.send(&mut p.input, 8).unwrap();
    Message::read(&mut p).unwrap()
}
fn app() -> App {
    App {
        name: NAME.into(),
        desktop: (OTHER.into(), ROOT.into()),
        id: 42,
    }
}

fn request(v: &View<'_>, id: u64, iface: &str, method: &str, sig: &str, args: &[i32]) -> Message {
    let mut m = call(&path(id), iface, method, sig);
    for &i in args {
        m.body.i(i)
    }
    let a = round(&v.answer(&round(&m)).unwrap());
    assert_eq!(a.kind, 2, "{method}: {}", a.error);
    a
}
fn property(v: &View<'_>, id: u64, iface: &str, key: &str) -> Message {
    let mut m = call(&path(id), PROPS, "Get", "ss");
    m.body.string(iface);
    m.body.string(key);
    let a = round(&v.answer(&round(&m)).unwrap());
    assert_eq!(a.signature, "v", "{key}");
    a
}
fn check_surface(x: &mut Ui) {
    let link = x.access_link();
    let tree = tree(x);
    let v = View {
        app: &app(),
        tree: &tree,
        origin: None,
        link: &link,
    };
    let q = call(map::CACHE, "org.a11y.atspi.Cache", "GetItems", "");
    let cache = round(&v.answer(&round(&q)).unwrap());
    assert_eq!(cache.signature, "a((so)(so)(so)iiassusau)");
    let mut items = cache.cursor().array(8).unwrap();
    for id in [0].into_iter().chain(tree.nodes.iter().map(|n| n.id)) {
        let mut obj = items;
        obj.align(8).unwrap();
        assert_eq!(obj.string().unwrap(), NAME);
        assert_eq!(obj.string().unwrap(), path(id));
        obj.skip("(so)").unwrap();
        let parent = property(&v, id, ACCESS, "Parent");
        let mut p = parent.cursor();
        assert_eq!(p.sig().unwrap(), "(so)");
        p.align(8).unwrap();
        obj.align(8).unwrap();
        assert_eq!(obj.string().unwrap(), p.string().unwrap());
        assert_eq!(obj.string().unwrap(), p.string().unwrap());
        let index = request(&v, id, ACCESS, "GetIndexInParent", "", &[]);
        assert_eq!(obj.i().unwrap(), index.cursor().i().unwrap());
        obj.i().unwrap();
        obj.skip("as").unwrap();
        obj.string().unwrap();
        let role = request(&v, id, ACCESS, "GetRole", "", &[])
            .cursor()
            .u()
            .unwrap();
        assert_eq!(obj.u().unwrap(), role);
        match tree.get(id).map(|n| n.role) {
            None => assert_eq!(role, 75),
            Some(Role::Document) => assert_eq!(role, 60),
            Some(Role::Field) => assert_eq!(role, 79),
            Some(Role::Dialog) => assert_eq!(role, 16),
            Some(Role::Window) => assert_eq!(role, 23),
            _ => (),
        }
        items.skip("((so)(so)(so)iiassusau)").unwrap();
        for (method, sig) in [
            ("GetRoleName", "s"),
            ("GetLocalizedRoleName", "s"),
            ("GetState", "au"),
            ("GetApplication", "(so)"),
            ("GetRelationSet", "a(ua(so))"),
            ("GetAttributes", "a{ss}"),
        ] {
            let a = request(&v, id, ACCESS, method, "", &[]);
            assert_eq!(a.signature, sig, "{method}");
        }
        let interfaces = request(&v, id, ACCESS, "GetInterfaces", "", &[]);
        let mut list = interfaces.cursor().array(4).unwrap();
        while !list.done() {
            let iface = list.string().unwrap();
            let mut m = call(&path(id), PROPS, "GetAll", "s");
            m.body.string(iface);
            let a = round(&v.answer(&round(&m)).unwrap());
            assert_eq!(a.signature, "a{sv}");
            if iface == ACTION {
                request(&v, id, ACTION, "GetActions", "", &[]);
            }
            if iface == TEXT {
                request(&v, id, TEXT, "GetText", "ii", &[0, -1]);
                request(&v, id, TEXT, "GetDefaultAttributes", "", &[]);
                request(&v, id, TEXT, "GetAttributeRun", "ib", &[0, 1]);
                request(&v, id, TEXT, "GetCharacterExtents", "iu", &[0, 1]);
                request(&v, id, TEXT, "GetSelection", "i", &[0]);
            }
        }
        let name = property(&v, id, ACCESS, "Name");
        let mut c = name.cursor();
        assert_eq!(c.sig().unwrap(), "s");
        assert_eq!(
            c.string().unwrap(),
            tree.get(id).map_or("Xiu", |n| n.name.as_str())
        );
        let children = request(&v, id, ACCESS, "GetChildren", "", &[]);
        let mut c = children.cursor().array(8).unwrap();
        for &child in tree.get(id).map_or(&[tree.root().id][..], |n| &n.children) {
            c.align(8).unwrap();
            assert_eq!(c.string().unwrap(), NAME);
            assert_eq!(c.string().unwrap(), path(child));
        }
        assert!(c.done());
    }
    assert!(items.done());
    let unknown = round(&v.answer(&round(&call(ROOT, ACCESS, "Other", ""))).unwrap());
    assert_eq!(unknown.error, "org.freedesktop.DBus.Error.UnknownMethod");
}
#[test]
fn cache_and_interfaces_across_surfaces() {
    check_surface(&mut root());
    for surface in 0..7 {
        let (mut x, _h) = named();
        match surface {
            1 => {
                press(&mut x, "f", BOTH);
            }
            2 => {
                press(&mut x, "t", BOTH);
            }
            3 => {
                x.open_menu();
            }
            4 => {
                x.paste_in_tab(0, "one\ntwo");
            }
            5 => {
                x.open_preferences();
            }
            6 => {
                x.keyboard.menu();
            }
            _ => (),
        }
        show(&mut x);
        check_surface(&mut x)
    }
}

#[cfg(feature = "page")]
#[test]
fn an_html_page_answers_like_the_other_surfaces() {
    let folder = crate::page::tests::Folder::new();
    let source = crate::page::tests::written(&folder.page(
        "<a href='#x'><lm-icon title=Jump letters=J></lm-icon></a><lm-menu title=Tools></lm-menu>",
    ));
    source.lock().unwrap().layout([640., 280.], 1.).unwrap();
    let mut x = root();
    x.html.source = Some(source);
    x.shell.as_mut().unwrap().set_overlay(false);
    let state = |x: &mut Ui, name: &str| {
        show(x);
        check_surface(x);
        let link = x.access_link();
        let t = tree(x);
        let v = View {
            app: &app(),
            tree: &t,
            origin: None,
            link: &link,
        };
        let id = t.nodes.iter().find(|n| n.name == name).unwrap().id;
        let role = request(&v, id, ACCESS, "GetRole", "", &[]);
        let states = request(&v, id, ACCESS, "GetState", "", &[]);
        let bits = states.cursor().array(4).unwrap().u().unwrap();
        (id, role.cursor().u().unwrap(), bits >> 9 & 3)
    };
    assert_eq!(state(&mut x, "Jump").1, 88);
    let (menu, _, closed) = state(&mut x, "Tools");
    assert_eq!(closed, 1, "expandable and not expanded");
    x.access_step(0, menu, Action::Press);
    assert_eq!(state(&mut x, "Tools").2, 3);
}

#[test]
fn window_and_screen_geometry_selection_and_action_handoff() {
    let (mut x, _h) = named();
    let link = x.access_link();
    link.connect();
    show(&mut x);
    let t = tree(&x);
    let mut v = View {
        app: &app(),
        tree: &t,
        origin: None,
        link: &link,
    };
    let root = t.root().id;
    let rect = |v: &View<'_>, coord| {
        let a = request(v, root, COMPONENT, "GetExtents", "u", &[coord]);
        let mut c = a.cursor();
        [
            c.i().unwrap(),
            c.i().unwrap(),
            c.i().unwrap(),
            c.i().unwrap(),
        ]
    };
    assert_eq!(rect(&v, 0), [i32::MIN, i32::MIN, 640, 320]);
    assert_eq!(rect(&v, 1), [0, 0, 640, 320]);
    v.origin = Some((-20, 8));
    assert_eq!(rect(&v, 0), [-20, 8, 640, 320]);
    let hit = request(
        &v,
        root,
        COMPONENT,
        "GetAccessibleAtPoint",
        "iiu",
        &[300, 168, 0],
    );
    let mut c = hit.cursor();
    assert_eq!(c.string().unwrap(), NAME);
    assert_eq!(c.string().unwrap(), path(t.document().unwrap().id));
    let tabs = t.nodes.iter().find(|n| n.role == Role::TabList).unwrap();
    let selected = request(&v, tabs.id, SELECT, "GetSelectedChild", "i", &[0]);
    let mut c = selected.cursor();
    c.string().unwrap();
    assert_eq!(c.string().unwrap(), path(tabs.children[2]));
    assert_eq!(
        request(&v, tabs.id, SELECT, "SelectChild", "i", &[1])
            .cursor()
            .u()
            .unwrap(),
        1
    );
    let menu = t.nodes.iter().find(|n| n.name == "Menu").unwrap();
    assert_eq!(
        request(&v, menu.id, ACTION, "DoAction", "i", &[0])
            .cursor()
            .u()
            .unwrap(),
        1
    );
    let mut asks = x.surfaces.access.wake();
    assert!(asks.pop_front() == Some((tabs.children[1], Action::Select)));
    assert!(asks.pop_front() == Some((menu.id, Action::Press)));
}

#[test]
fn offsets_history_and_only_echoed_visible_text() {
    let (mut x, h) = named();
    feed(&h[1], &mut x, "\r\n界😀 one\r\n".as_bytes());
    x.ime_event(winit::event::Ime::Commit("private".into()));
    feed(&h[1], &mut x, b"\x1b[8mconcealed\x1b[0m");
    show(&mut x);
    let link = x.access_link();
    let t = tree(&x);
    let v = View {
        app: &app(),
        tree: &t,
        link: &link,
        origin: None,
    };
    let id = t.document().unwrap().id;
    let all = request(&v, id, TEXT, "GetText", "ii", &[0, -1]);
    let text = all.cursor().string().unwrap();
    assert!(text.starts_with("front\n界😀 one\n"));
    for word in ["private", "concealed", "behind"] {
        assert!(!text.contains(word))
    }
    for (at, unit, expected, start, end) in [
        (6, 0, "界", 6, 7),
        (7, 0, "😀", 7, 8),
        (10, 1, "one", 9, 12),
        (8, 3, "界😀 one\n", 6, 13),
        (9, 4, "界😀 one\n", 6, 13),
    ] {
        let a = request(&v, id, TEXT, "GetStringAtOffset", "iu", &[at, unit]);
        let mut c = a.cursor();
        assert_eq!(
            (c.string().unwrap(), c.i().unwrap(), c.i().unwrap()),
            (expected, start, end)
        )
    }
    let emoji = request(&v, id, TEXT, "GetCharacterAtOffset", "i", &[7]);
    assert_eq!(emoji.cursor().i().unwrap(), '😀' as i32);
    feed(&h[1], &mut x, &b"next\r\n".repeat(40));
    x.surfaces
        .tabs
        .as_mut()
        .unwrap()
        .scroll(crate::tab::scroll::Motion::Top);
    show(&mut x);
    let t = tree(&x);
    let a = request(&View { tree: &t, ..v }, id, TEXT, "GetText", "ii", &[6, 8]);
    assert_eq!(a.cursor().string().unwrap(), "界😀");
}

#[test]
fn frame_deltas_and_flood() {
    let (mut x, h) = named();
    let link = x.access_link();
    let mut last = tree(&x);
    let mut collect = |x: &mut Ui| {
        show(x);
        let t = tree(x);
        let r = &mut x.surfaces.access;
        let v = View {
            app: &app(),
            tree: &t,
            link: &link,
            origin: None,
        };
        let signals = v.signals(Some(&last), &r.take_changes(), &r.take_events());
        last = t;
        signals
            .iter()
            .map(|m| {
                let q = round(m);
                (q.member.clone(), q.cursor().string().unwrap().to_owned())
            })
            .collect::<Vec<_>>()
    };
    let has = |list: &Vec<(String, String)>, member: &str, detail: &str| {
        list.contains(&(member.into(), detail.into()))
    };
    feed(&h[1], &mut x, b"x");
    let a = collect(&mut x);
    assert!(
        has(&a, "TextChanged", "insert")
            && has(&a, "TextCaretMoved", "")
            && !has(&a, "Announcement", "")
    );
    assert!(collect(&mut x).is_empty());
    feed(&h[1], &mut x, b"\r\x1b[Kspoken output");
    let a = collect(&mut x);
    assert!(has(&a, "TextChanged", "delete") && has(&a, "Announcement", ""));
    x.select_id(1);
    let a = collect(&mut x);
    assert!(
        has(&a, "ChildrenChanged", "remove")
            && has(&a, "StateChanged", "focused")
            && has(&a, "SelectionChanged", "")
    );
    x.paste_in_tab(0, "first\nsecond");
    let a = collect(&mut x);
    assert!(has(&a, "ChildrenChanged", "add") && has(&a, "StateChanged", "focused"));
    let slot = Pending::default();
    for _ in 0..300 {
        slot.post(events::Frame {
            tree: tree(&x),
            changes: vec![],
            events: vec![
                Event::TextInserted {
                    at: 0,
                    text: "x".into(),
                },
                Event::CaretMoved,
            ],
            origin: None,
        })
    }
    let frame = slot.take().unwrap();
    assert!(slot.take().is_none());
    assert!(matches!(
        &*frame.events,
        [Event::MuchOutput(_), Event::CaretMoved]
    ));
    assert!(matches!(frame.changes[0], Change::Everything));
    for _ in 0..3 {
        slot.post(events::Frame {
            tree: tree(&x),
            changes: vec![],
            events: vec![Event::CaretMoved],
            origin: None,
        });
    }
    assert!(matches!(&*slot.take().unwrap().events, [Event::CaretMoved]));
}

fn status(body: &mut Bytes, enabled: bool, reader: bool) {
    body.array(8, |b| {
        for (key, on) in [("IsEnabled", enabled), ("ScreenReaderEnabled", reader)] {
            b.align(8);
            b.string(key);
            b.sig("b");
            b.u(on.into())
        }
    })
}
fn change(enabled: bool, reader: bool) -> Message {
    let mut m = Message::signal("/org/a11y/bus", PROPS, "PropertiesChanged", "sa{sv}as");
    m.sender = OTHER.into();
    m.body.string("org.a11y.Status");
    status(&mut m.body, enabled, reader);
    m.body.u(0);
    m
}

struct Script {
    link: Link,
    tree: Arc<Tree>,
    /// What the window shows by the time the frame is sent.
    live: Arc<Tree>,
    frames: Arc<Pending>,
    step: usize,
    delays: Rc<RefCell<Vec<Duration>>>,
    reader: Rc<RefCell<Vec<u8>>>,
}
impl Host for Script {
    type Stream = Pair;
    fn open(&self, address: Option<&str>) -> Result<Bus<Pair>> {
        let mut p = Pair::new();
        if address.is_none() {
            if self.delays.borrow().is_empty() {
                return Err(ErrorKind::ConnectionRefused.into());
            }
            p.queue(reply(2, BUS, ""));
            p.queue(reply(3, BUS, ""));
            let mut m = reply(4, OTHER, "a{sv}");
            status(&mut m.body, true, false);
            p.queue(m);
            p.queue(change(false, true));
            p.queue(change(true, true));
            let mut m = reply(5, OTHER, "s");
            m.body.string("unix:abstract=reader");
            p.queue(m);
            p.queue(change(true, false));
        } else {
            assert_eq!(address, Some("unix:abstract=reader"));
            if self.delays.borrow().len() == 2 {
                p.output = self.reader.clone();
            }
            p.queue(reply(2, BUS, ""));
            let mut m = call(ROOT, PROPS, "Set", "ssv");
            m.body.string("org.a11y.atspi.Application");
            m.body.string("Id");
            m.body.sig("i");
            m.body.i(48);
            p.queue(m);
            let mut m = reply(3, OTHER, "(so)");
            m.body.object(OTHER, ROOT);
            p.queue(m);
            let mut m = call(ROOT, PROPS, "Get", "ss");
            m.body.string("org.a11y.atspi.Application");
            m.body.string("Id");
            p.queue(m);
            p.queue(call(ROOT, ACCESS, "Missing", ""));
        }
        let mut bus = Bus::open(p, 1000)?;
        if address.is_some() && self.delays.borrow().len() == 1 {
            // The bus accepted Hello but stopped reading. Registration
            // must release the subscription before the next attempt.
            bus.io.blocked = true;
        }
        Ok(bus)
    }
    fn wait(&mut self, _: &Pair, reader: Option<&Pair>) -> Result<Ready> {
        self.step += 1;
        let mut r = Ready::default();
        match self.step {
            1 | 2 => {
                assert!(!self.link.state().wanted);
                assert!(reader.is_none());
                r.session = true
            }
            3 => {
                assert!(self.link.state().wanted);
                self.link.publish(Some(self.live.clone()));
                self.frames.post(events::Frame {
                    tree: self.tree.clone(),
                    changes: vec![],
                    events: vec![],
                    origin: None,
                });
                r.frame = true
            }
            4 | 5 => {
                assert!(reader.is_some());
                r.reader = true
            }
            6 => r.session = true,
            7 => {
                assert!(
                    reader.is_none() && self.link.tree().is_none() && !self.link.state().wanted
                );
                return Err(wire::bad());
            }
            _ => panic!(),
        }
        Ok(r)
    }
    fn pause(&mut self, d: Duration) -> bool {
        assert!(!self.link.state().wanted && self.link.tree().is_none());
        assert!(self.frames.take().is_none());
        self.step = 0;
        let mut delays = self.delays.borrow_mut();
        delays.push(d);
        delays.len() < 3
    }
}

#[test]
fn authentication_monitor_activation_embed_calls_disconnect_and_backoff() {
    let mut x = root();
    let link = x.access_link();
    let frames = Arc::<Pending>::default();
    let delays = Rc::new(RefCell::new(Vec::new()));
    let reader = Rc::new(RefCell::new(Vec::new()));
    run(
        Script {
            link: link.clone(),
            tree: tree(&x),
            live: tree(&x),
            frames: frames.clone(),
            step: 0,
            delays: delays.clone(),
            reader: reader.clone(),
        },
        link,
        frames,
    );
    assert_eq!(
        &*delays.borrow(),
        &[250, 500, 1000].map(Duration::from_millis)
    );
    let output = reader.borrow();
    let mut wire = output.strip_prefix(HELLO).unwrap();
    for name in ["Hello", "AddMatch", "Embed"] {
        let q = Message::read(&mut wire).unwrap();
        assert_eq!(q.member, name);
        if name == "Embed" {
            let mut c = q.cursor();
            assert_eq!(c.string().unwrap(), NAME);
            assert_eq!(c.string().unwrap(), ROOT)
        }
    }
    assert_eq!(Message::read(&mut wire).unwrap().kind, 2);
    let mut saw_focus = false;
    loop {
        let m = Message::read(&mut wire).unwrap();
        if m.kind == 2 {
            let mut c = m.cursor();
            assert_eq!(c.sig().unwrap(), "i");
            assert_eq!(c.i().unwrap(), 48);
            break;
        }
        saw_focus |= m.member == "StateChanged" && m.cursor().string().unwrap() == "focused"
    }
    assert!(saw_focus);
    assert_eq!(
        Message::read(&mut wire).unwrap().error,
        "org.freedesktop.DBus.Error.UnknownMethod"
    );
    assert!(wire.is_empty());
    let mut bus = Bus::open(Pair::new(), 1000).unwrap();
    bus.io.blocked = true;
    assert_eq!(
        bus.send(&call(ROOT, ACCESS, "GetRole", ""))
            .unwrap_err()
            .kind(),
        ErrorKind::TimedOut
    );
}

#[test]
fn a_frame_of_a_tab_that_is_gone_from_sight_is_not_told() {
    let (mut x, _h) = named();
    let link = x.access_link();
    let old = tree(&x);
    x.select_id(1);
    show(&mut x);
    let live = tree(&x);
    assert_ne!(old.document().unwrap().id, live.document().unwrap().id);
    let told = |live: &Arc<Tree>| {
        let frames = Arc::<Pending>::default();
        let reader = Rc::new(RefCell::new(Vec::new()));
        run(
            Script {
                link: link.clone(),
                tree: old.clone(),
                live: live.clone(),
                frames: frames.clone(),
                step: 0,
                delays: Rc::default(),
                reader: reader.clone(),
            },
            link.clone(),
            frames,
        );
        let output = reader.borrow();
        let mut wire = output.strip_prefix(HELLO).unwrap();
        let mut events = 0;
        while !wire.is_empty() {
            events += usize::from(Message::read(&mut wire).unwrap().kind == 4);
        }
        events
    };
    assert!(told(&old) > 0);
    assert_eq!(told(&live), 0);
}

#[test]
fn only_the_registry_numbers_the_application() {
    let mut x = root();
    let link = x.access_link();
    let tree = tree(&x);
    let v = View {
        app: &app(),
        tree: &tree,
        origin: None,
        link: &link,
    };
    for (sender, id) in [(OTHER, Some(48)), (":1.99", None)] {
        let mut m = call(ROOT, PROPS, "Set", "ssv");
        m.sender = sender.into();
        m.body.string("org.a11y.atspi.Application");
        m.body.string("Id");
        m.body.sig("i");
        m.body.i(48);
        let mut bus = Bus::open(Pair::new(), 1000).unwrap();
        assert_eq!(bus.serve(&round(&m), &v).unwrap(), id, "{sender}");
    }
}

#[test]
fn both_orders_extensions_and_rejection_before_allocation() {
    // Big-endian method return, with an unfamiliar header variant between
    // ReplySerial and Signature.
    let mut data = vec![
        b'B', 2, 0, 1, 0, 0, 0, 4, 0, 0, 0, 7, 0, 0, 0, 23, 5, 1, b'u', 0, 0, 0, 0, 6, 42, 1, b'u',
        0, 0, 0, 0, 1, 8, 1, b'g', 0, 1, b'i', 0, 0, 0, 0, 1, 2,
    ];
    let read = |b: &[u8]| {
        Message::read(&mut Pair {
            input: b.iter().copied().collect(),
            ..Pair::default()
        })
    };
    let m = read(&data).unwrap();
    assert_eq!(m.reply, 6);
    assert_eq!(m.cursor().i().unwrap(), 258);
    for end in 0..data.len() {
        assert!(read(&data[..end]).is_err())
    }
    for (i, b) in [
        (0, 0),
        (1, 0),
        (3, 2),
        (11, 0),
        (23, 0),
        (24, 5),
        (26, b'!'),
        (37, b'b'),
        (38, 1),
        (39, 1),
    ] {
        let mut copy = data.clone();
        copy[i] = b;
        assert!(read(&copy).is_err(), "{i}")
    }
    data[4..8].fill(255);
    let mut pair = Pair {
        input: data.into(),
        ..Pair::default()
    };
    assert!(Message::read(&mut pair).is_err());
    assert_eq!(pair.input.len(), 28);
    for (object, iface, member) in [
        ("/bad//path", ACCESS, "Ok"),
        (ROOT, "bad..name", "Ok"),
        (ROOT, ACCESS, "7bad"),
    ] {
        let mut p = Pair::default();
        p.queue(call(object, iface, member, ""));
        assert!(Message::read(&mut p).is_err())
    }
    let mut p = Pair::new();
    p.input[4] = b'!';
    assert!(Bus::open(p, 1000).is_err());
}

#[test]
fn field_value_caret_and_state() {
    let (mut x, _h) = named();
    press(&mut x, "f", BOTH);
    show(&mut x);
    let before = tree(&x);
    x.surfaces.access.take_changes();
    press(&mut x, "a", NONE);
    show(&mut x);
    let tree = tree(&x);
    let link = x.access_link();
    let v = View {
        app: &app(),
        tree: &tree,
        origin: None,
        link: &link,
    };
    let id = tree.focus.unwrap();
    let m = property(&v, id, "org.a11y.atspi.Value", "Text");
    let mut c = m.cursor();
    assert_eq!(c.sig().unwrap(), "s");
    assert_eq!(c.string().unwrap(), "a");
    let state = request(&v, id, ACCESS, "GetState", "", &[]);
    let mut c = state.cursor().array(4).unwrap();
    assert_ne!(c.u().unwrap() & (1 << 12), 0);
    let signals = v.signals(Some(&before), &x.surfaces.access.take_changes(), &[]);
    for member in ["TextChanged", "PropertyChange", "TextCaretMoved"] {
        assert!(
            signals
                .iter()
                .any(|m| m.member == member && m.path == path(id)),
            "{member}"
        )
    }
}

#[test]
fn edit_and_selection_use_scalars_and_the_live_node() {
    let (mut x, _h) = named();
    let link = x.access_link();
    link.connect();
    press(&mut x, "f", BOTH);
    for key in ["f", "r", "o"] {
        press(&mut x, key, NONE);
    }
    press(&mut x, "ArrowLeft", BOTH);
    show(&mut x);
    let t = link.tree().unwrap();
    let id = t.focus.unwrap();
    let v = View {
        app: &app(),
        tree: &t,
        link: &link,
        origin: None,
    };
    let selection = request(&v, id, TEXT, "GetSelection", "i", &[0]);
    let mut c = selection.cursor();
    assert_eq!((c.i().unwrap(), c.i().unwrap()), (0, 3));
    assert_eq!(
        request(&v, id, TEXT, "GetNSelections", "", &[])
            .cursor()
            .i()
            .unwrap(),
        1
    );
    assert_eq!(
        request(&v, id, TEXT, "SetCaretOffset", "i", &[1])
            .cursor()
            .u()
            .unwrap(),
        1
    );
    let (target, action) = x.surfaces.access.wake().pop_front().unwrap();
    x.access_step(0, target, action);
    show(&mut x);
    assert_eq!(tree(&x).get(id).unwrap().line.as_ref().unwrap().caret, 1);
    let set = |text: &str| {
        let mut m = call(
            &path(id),
            "org.a11y.atspi.EditableText",
            "SetTextContents",
            "s",
        );
        m.body.string(text);
        round(&v.answer(&round(&m)).unwrap()).cursor().u().unwrap()
    };
    assert_eq!(set("a\nb"), 0);
    assert_eq!(set("界😀"), 1);
    assert!(x.surfaces.access.wake().pop_front() == Some((id, Action::SetValue("界😀".into()))));
    press(&mut x, "Escape", NONE);
    show(&mut x);
    assert_eq!(set("gone"), 0);
    let live = link.tree().unwrap();
    let doc = live.document().unwrap().id;
    x.select_id(1);
    let withdrawn = link.tree().unwrap();
    let q = call(&path(doc), TEXT, "GetText", "ii");
    let answer = View {
        tree: &withdrawn,
        ..v
    }
    .answer(&q)
    .unwrap();
    assert_eq!(answer.kind, 3);
    assert!(!String::from_utf8_lossy(&answer.body.0).contains("front"));
}

#[test]
fn invalid_variants_and_headers_are_fatal_but_an_unfamiliar_field_is_skipped() {
    let mut q = call(ROOT, ACCESS, "GetRole", "");
    q.sender = "not unique".into();
    let mut p = Pair::default();
    p.queue(q);
    assert!(Message::read(&mut p).is_err());
    for sig in ["()", "a{vv}", "a", "(ss", "{ss}", "v", "a{sv}"] {
        let mut q = call(ROOT, ACCESS, "Unknown", sig);
        q.body.u(16);
        let mut p = Pair::default();
        p.queue(q);
        assert!(Message::read(&mut p).is_err(), "{sig}");
    }
    let mut q = call(ROOT, ACCESS, "Unknown", "v");
    for _ in 0..40 {
        q.body.sig("v")
    }
    q.body.sig("s");
    q.body.string("ignored");
    let mut p = Pair::default();
    p.queue(q);
    assert!(Message::read(&mut p).is_err());
    let mut m = reply(1, BUS, "");
    m.destination.clear();
    let mut bytes = Vec::new();
    m.send(&mut bytes, 1).unwrap();
    let end = 16 + u32::from_le_bytes(bytes[12..16].try_into().unwrap()) as usize;
    bytes.truncate(end);
    let mut body = Bytes(bytes);
    body.align(8);
    body.0.push(75);
    body.sig("a{sv}");
    status(&mut body, true, true);
    let size = body.0.len() - 16;
    body.0[12..16].copy_from_slice(&(size as u32).to_le_bytes());
    body.align(8);
    let mut p = Pair {
        input: body.0.into(),
        ..Pair::default()
    };
    assert_eq!(Message::read(&mut p).unwrap().reply, 1);
}

// As for the UIA window hook, cover the edge that a headless frame
// cannot exercise. Otherwise removing just the startup call leaves a
// working protocol in tests and an empty window for the reader.
#[test]
fn linux_window_installs_and_feeds_the_provider() {
    let flat = |s: &str| s.split_whitespace().collect::<String>();
    let window = flat(include_str!("../../../window.rs"));
    let access = flat(include_str!("../../access.rs"));
    assert!(window.contains(r#"#[cfg(target_os="linux")]self.answer_atspi(&window);"#));
    assert!(access.contains("atspi::Teller::start(link,"));
    assert!(access.contains("teller.tell(tree,changes,events);"));
    assert!(access.contains("self.surfaces.access.tell();"));
}
