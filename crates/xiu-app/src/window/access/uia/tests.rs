//! The provider through its tables, in this process: no window, no screen and no COM start-up.
#[path = "range_tests.rs"]
mod range_tests;
use super::super::super::*;
use super::super::surface_tests::{
    BOTH, NONE, Ui, ask as act, feed, named, press, root, show, tree,
};
use super::super::tree::{Action, Role, Tree};
use super::super::uia_map::{Pattern, Signal, Value, id};
use super::com::client::{
    Held, List, ask, asks_for_root_of, flag, guarded, no_value, nobody, tell, wide,
};
use super::com::*;
use super::*;
use crate::tab::scroll::Motion;
use crate::tab::tests::Harness;
use std::sync::atomic::{AtomicI32, AtomicU32};
use windows_sys::Win32::Foundation::{E_NOINTERFACE, E_POINTER, S_OK};
use windows_sys::Win32::UI::WindowsAndMessaging::WM_GETOBJECT;
use windows_sys::core::{GUID, IID_IUnknown};
use xiu_core::shell::Key as EditorKey;

/// Where the client area is on the screen.
const AT: (f64, f64) = (1000., 200.);

/// The window's side, with what was raised.
#[derive(Clone, Default)]
struct Desk(Arc<Record>);

#[derive(Default)]
struct Record {
    silent: AtomicBool,
    state: AtomicI32,
    listens: AtomicU32,
    raised: Mutex<Vec<String>>,
    /// Asked whenever something is raised.
    check: Mutex<Option<Box<dyn Fn() + Send>>>,
}

impl System for Desk {
    fn origin(&self) -> Option<(f64, f64)> {
        Some(AT)
    }
    fn state(&self) -> i32 {
        self.0.state.load(Ordering::Relaxed)
    }
    fn host(&self) -> Answer<Foreign> {
        Ok(Foreign::NONE)
    }
    fn listening(&self) -> bool {
        self.0.listens.fetch_add(1, Ordering::Relaxed);
        !self.0.silent.load(Ordering::Relaxed)
    }
    fn raise(&self, element: Element, signal: Signal) {
        if let Some(check) = &*self.0.check.lock().unwrap() {
            check();
        }
        let name = element.node(|_, n| Ok(format!("{:?} {}", n.role, n.name)));
        let name = name.unwrap();
        let value = |v: Option<Value>| match v {
            None => "none".into(),
            Some(Value::Bool(b)) => b.to_string(),
            Some(Value::Int(n)) => n.to_string(),
            Some(Value::Text(s)) => format!("{s:?}"),
            Some(Value::NotSupported) => unreachable!(),
        };
        let what = match signal {
            Signal::Event(_, id::FOCUSED) => "focus".into(),
            Signal::Event(_, id::TEXT_CHANGED) => "text".into(),
            Signal::Event(_, id::TEXT_SELECTION) => "caret".into(),
            Signal::Event(_, id::LIVE_CHANGED) => "live".into(),
            Signal::Event(_, id::ITEM_SELECTED) => "selected".into(),
            Signal::Event(_, other) => other.to_string(),
            Signal::Structure(_, id::REORDERED) => "reordered".into(),
            Signal::Structure(..) => "children".into(),
            Signal::Property {
                property, old, new, ..
            } => format!("{property}: {} -> {}", value(old), value(new)),
            Signal::Say { text, latest, .. } => {
                format!("says {text:?}{}", if latest { " (latest)" } else { "" })
            }
        };
        self.0
            .raised
            .lock()
            .unwrap()
            .push(format!("{name}: {what}"));
    }
}

impl Desk {
    fn take(&self) -> Vec<String> {
        std::mem::take(&mut self.0.raised.lock().unwrap())
    }
}

/// What a window's hook does, and the root for its first question.
fn asked(x: &mut Ui) -> (Held, Desk) {
    let desk = Desk::default();
    let server = Arc::new(Server::new(x.access_link(), Box::new(desk.clone())));
    x.surfaces.access.teller = Some(Teller {
        server: server.clone(),
        told: None,
        _hook: None,
    });
    let root = Held::new(server.answer());
    x.surfaces.access.wake();
    (root, desk)
}

/// As [`named`], with a reader.
fn read() -> (Ui, Vec<Harness>, Held, Desk) {
    let (mut x, h) = named();
    let (root, desk) = asked(&mut x);
    show(&mut x);
    desk.take();
    (x, h, root, desk)
}

fn step(from: &Held, direction: i32) -> Option<Held> {
    ask!(from, FragmentTable.navigate(direction)).unwrap()
}

fn property(of: &Held, id: i32) -> Option<Value> {
    ask!(of, SimpleTable.property(id)).unwrap()
}

fn name(of: &Held) -> String {
    match property(of, id::NAME) {
        Some(Value::Text(name)) => name,
        _ => String::new(),
    }
}

fn find(from: &Held, wanted: &str) -> Held {
    fn below(at: &Held, wanted: &str) -> Option<Held> {
        let mut child = step(at, win::NavigateDirection_FirstChild);
        while let Some(at) = child {
            if name(&at) == wanted {
                return Some(at);
            }
            if let Some(found) = below(&at, wanted) {
                return Some(found);
            }
            child = step(&at, win::NavigateDirection_NextSibling);
        }
        None
    }
    below(from, wanted).unwrap_or_else(|| panic!("no {wanted:?}"))
}

fn runtime_id(of: &Held) -> Vec<i32> {
    match ask!(of, FragmentTable.runtime_id()).unwrap() {
        List::Whole(ids) => ids,
        List::None => Vec::new(),
        _ => panic!("not numbers"),
    }
}

fn is(value: Option<Value>, wanted: Value) -> bool {
    value.is_some_and(|v| v == wanted)
}

/// The actions that wait for the event loop.
fn waiting(x: &mut Ui) -> Vec<(Id, Action)> {
    x.surfaces.access.wake().into()
}

#[test]
fn the_numbers_are_those_of_windows() {
    for (ours, windows) in [
        (id::BUTTON, win::UIA_ButtonControlTypeId),
        (id::EDIT, win::UIA_EditControlTypeId),
        (id::MENU, win::UIA_MenuControlTypeId),
        (id::MENU_ITEM, win::UIA_MenuItemControlTypeId),
        (id::RADIO, win::UIA_RadioButtonControlTypeId),
        (id::TAB, win::UIA_TabControlTypeId),
        (id::TAB_ITEM, win::UIA_TabItemControlTypeId),
        (id::TEXT, win::UIA_TextControlTypeId),
        (id::DOCUMENT, win::UIA_DocumentControlTypeId),
        (id::WINDOW, win::UIA_WindowControlTypeId),
        (id::PANE, win::UIA_PaneControlTypeId),
        (id::CONTROL_TYPE, win::UIA_ControlTypePropertyId),
        (id::LOCALIZED_TYPE, win::UIA_LocalizedControlTypePropertyId),
        (id::NAME, win::UIA_NamePropertyId),
        (id::ACCELERATOR, win::UIA_AcceleratorKeyPropertyId),
        (id::HAS_FOCUS, win::UIA_HasKeyboardFocusPropertyId),
        (id::FOCUSABLE, win::UIA_IsKeyboardFocusablePropertyId),
        (id::ENABLED, win::UIA_IsEnabledPropertyId),
        (id::PASSWORD, win::UIA_IsPasswordPropertyId),
        (id::OFFSCREEN, win::UIA_IsOffscreenPropertyId),
        (id::FRAMEWORK, win::UIA_FrameworkIdPropertyId),
        (id::VALUE, win::UIA_ValueValuePropertyId),
        (id::IS_SELECTED, win::UIA_SelectionItemIsSelectedPropertyId),
        (id::TOGGLE_STATE, win::UIA_ToggleToggleStatePropertyId),
        (id::VALID, win::UIA_IsDataValidForFormPropertyId),
        (id::LIVE, win::UIA_LiveSettingPropertyId),
        (id::POSITION, win::UIA_PositionInSetPropertyId),
        (id::SET_SIZE, win::UIA_SizeOfSetPropertyId),
        (id::DESCRIPTION, win::UIA_FullDescriptionPropertyId),
        (id::DIALOG, win::UIA_IsDialogPropertyId),
        (id::FOCUSED, win::UIA_AutomationFocusChangedEventId),
        (
            id::ITEM_SELECTED,
            win::UIA_SelectionItem_ElementSelectedEventId,
        ),
        (
            id::TEXT_SELECTION,
            win::UIA_Text_TextSelectionChangedEventId,
        ),
        (id::TEXT_CHANGED, win::UIA_Text_TextChangedEventId),
        (id::LIVE_CHANGED, win::UIA_LiveRegionChangedEventId),
        (
            id::INVALIDATED,
            win::StructureChangeType_ChildrenInvalidated,
        ),
        (id::REORDERED, win::StructureChangeType_ChildrenReordered),
        (id::READ_ONLY, win::UIA_IsReadOnlyAttributeId),
    ] {
        assert_eq!(ours, windows);
    }
    let patterns = [
        win::UIA_InvokePatternId,
        win::UIA_SelectionPatternId,
        win::UIA_ValuePatternId,
        win::UIA_ScrollPatternId,
        win::UIA_WindowPatternId,
        win::UIA_SelectionItemPatternId,
        win::UIA_TextPatternId,
        win::UIA_TogglePatternId,
        win::UIA_TextPattern2Id,
    ];
    assert_eq!(Pattern::ALL.map(|(n, _)| n), patterns);
    // The message brings the number with its sign or without.
    let number = win::UiaRootObjectId;
    assert!(asks_for_root_of(WM_GETOBJECT, number as isize));
    assert!(asks_for_root_of(WM_GETOBJECT, number as u32 as isize));
    assert!(!asks_for_root_of(WM_GETOBJECT, -4));
    assert!(!asks_for_root_of(WM_GETOBJECT + 1, number as isize));
}

const ALL: [GUID; 11] = [
    SimpleTable::ID,
    FragmentTable::ID,
    RootTable::ID,
    InvokeTable::ID,
    ToggleTable::ID,
    ValueTable::ID,
    SelectionTable::ID,
    ItemTable::ID,
    ScrollTable::ID,
    WindowTable::ID,
    TextTable::ID,
];

#[test]
fn an_object_answers_for_its_interfaces_and_goes_with_its_last_reference() {
    let (mut x, _h, root, _desk) = read();
    let server = x.surfaces.access.teller.as_ref().unwrap().server.clone();
    let held = Arc::strong_count(&server);
    let tab = find(&root, "one");
    let own = tab.query(&IID_IUnknown).unwrap();
    for name in &ALL {
        if name.data1 == RootTable::ID.data1 {
            continue;
        }
        let face = tab.query(name).unwrap();
        // One identity, and from every interface to every other one.
        assert!(face.query(&IID_IUnknown).unwrap().is(&own));
        for other in &ALL {
            assert_eq!(
                face.query(other).is_ok(),
                other.data1 != RootTable::ID.data1
            );
        }
        // This one, `tab` and `own`.
        assert_eq!(face.counts(), (4, 3));
    }
    assert_eq!(tab.counts(), (3, 2));
    // The second version of the text is the first one with more.
    assert!(
        tab.query(&TEXT_2)
            .unwrap()
            .is(&tab.query(&TextTable::ID).unwrap())
    );
    // Only the window is a root.
    assert!(root.query(&RootTable::ID).is_ok());
    assert_eq!(tab.query(&RootTable::ID).err(), Some(E_NOINTERFACE));
    let unknown = GUID::from_u128(7);
    assert_eq!(tab.query(&unknown).err(), Some(E_NOINTERFACE));
    assert_eq!(tab.query_nothing(), (E_INVALIDARG, E_POINTER));
    assert_eq!(tab.counts(), (3, 2));

    // Everything that is handed out comes back: elements, ranges, arrays.
    let pattern = ask!(tab, SimpleTable.pattern(win::UIA_SelectionItemPatternId)).unwrap();
    let container = ask!(pattern.as_ref().unwrap(), ItemTable.container()).unwrap();
    let List::Objects(all) = ask!(container.as_ref().unwrap(), SelectionTable.selected()).unwrap()
    else {
        panic!("no elements")
    };
    assert_eq!(all.iter().map(name).collect::<Vec<_>>(), ["two"]);
    assert_eq!(all[0].counts(), (2, 1));
    assert!(Arc::strong_count(&server) > held);
    drop((tab, own, pattern, container, all));
    assert_eq!(Arc::strong_count(&server), held);
    x.surfaces.access.leave();
    drop(root);
    assert_eq!(Arc::strong_count(&server), 1);
}

/// The tree as it is navigated: the depth, whether it has the keys, and the name.
fn walk(at: &Held, depth: usize, forward: bool, out: &mut Vec<(usize, bool, String)>) {
    let focused = is(property(at, id::HAS_FOCUS), Value::Bool(true));
    let mut below = Vec::new();
    let (first, next) = if forward {
        (
            win::NavigateDirection_FirstChild,
            win::NavigateDirection_NextSibling,
        )
    } else {
        (
            win::NavigateDirection_LastChild,
            win::NavigateDirection_PreviousSibling,
        )
    };
    let mut child = step(at, first);
    while let Some(node) = child {
        let parent = step(&node, win::NavigateDirection_Parent).unwrap();
        assert_eq!(runtime_id(&parent), runtime_id(at));
        let mut part = Vec::new();
        walk(&node, depth + 1, forward, &mut part);
        if forward {
            below.extend(part);
        } else {
            below.splice(0..0, part);
        }
        child = step(&node, next);
    }
    out.push((depth, focused, name(at)));
    out.extend(below);
}

/// The same from the text form.
fn lines(tree: &Tree) -> Vec<(usize, bool, String)> {
    let text = tree.as_text();
    let line = |(line, node): (&str, &Node)| {
        let words = line.trim_start_matches(' ');
        let (focused, words) = words
            .strip_prefix('>')
            .map_or((false, words), |w| (true, w));
        let head = format!("{:?} {:?}", node.role, node.name);
        assert!(words.starts_with(&head), "{line}");
        (
            (line.len() - line.trim_start_matches(' ').len()) / 2,
            focused,
            node.name.clone(),
        )
    };
    text.lines().zip(&tree.nodes).map(line).collect()
}

type Open = fn(&mut Ui);

/// Opens each surface in turn, over two terminals and over Root.
fn surfaces(x: &mut Ui, mut look: impl FnMut(&mut Ui, &str)) {
    let open: [(&str, Open); 11] = [
        ("a terminal", |_| {}),
        ("a control", |x| {
            press(x, "F6", BOTH);
        }),
        ("its menu", |x| x.open_menu()),
        ("a search", |x| {
            x.surfaces.menu = None;
            x.pointer.focus = controls::Focus::default();
            x.open_find();
            for key in ["o", "n"] {
                press(x, key, NONE);
            }
        }),
        ("the address", |x| {
            x.surfaces.find = None;
            x.ask_address();
        }),
        ("a question", |x| {
            x.surfaces.address = None;
            x.paste_in_tab(0, "a\nb");
        }),
        ("Root", |x| {
            press(x, "Escape", NONE);
            x.select_id(ROOT);
            x.shell
                .as_mut()
                .unwrap()
                .key(EditorKey::Text("ls 界".into()));
        }),
        ("a message", |x| {
            x.surfaces.message = Some("Tab unknown".into())
        }),
        ("the preferences", |x| {
            x.surfaces.message = None;
            x.open_preferences();
        }),
        ("hidden text", |x| {
            press(x, "Escape", NONE);
            x.shell.as_mut().unwrap().set_overlay(false);
        }),
        ("no focus", |x| {
            x.shell.as_mut().unwrap().set_overlay(true);
            x.focus_lost();
        }),
    ];
    for (name, open) in open {
        open(x);
        x.sync_surfaces();
        show(x);
        look(x, name);
    }
}

#[test]
fn the_whole_tree_is_walked_either_way_as_its_text_form_has_it() {
    let (mut x, _h, root, _desk) = read();
    let mut different = std::collections::HashSet::new();
    surfaces(&mut x, |x, surface| {
        let tree = tree(x);
        assert!(different.insert(tree.as_text()), "{surface}");
        for forward in [true, false] {
            let mut walked = Vec::new();
            walk(&root, 0, forward, &mut walked);
            assert_eq!(walked, lines(&tree), "{surface}");
        }
        // The one with the keys, by the root's own answer.
        let focused = ask!(root, RootTable.focused()).unwrap();
        let wanted = tree.focus.filter(|f| *f != tree.root().id);
        let wanted = wanted.and_then(|id| tree.get(id)).map(|n| n.name.clone());
        assert_eq!(focused.map(|e| name(&e)), wanted, "{surface}");
    });
    assert!(step(&root, win::NavigateDirection_Parent).is_none());
    assert!(step(&root, win::NavigateDirection_NextSibling).is_none());
    assert_eq!(
        ask!(root, FragmentTable.navigate(9)).err(),
        Some(E_INVALIDARG)
    );
    // The window's name for Windows is its handle. Any other node has its own for good.
    assert!(runtime_id(&root).is_empty());
    let one = find(&root, "one");
    let wanted = tree(&x).nodes.iter().find(|n| n.name == "one").unwrap().id;
    assert_eq!(runtime_id(&one), [3, (wanted >> 32) as i32, wanted as i32]);
    let up = ask!(one, FragmentTable.root()).unwrap().unwrap();
    assert!(up.query(&RootTable::ID).is_ok());
}

#[test]
fn places_are_on_the_screen_and_a_point_there_finds_its_node() {
    let (mut x, _h, root, _desk) = read();
    surfaces(&mut x, |x, surface| {
        let tree = tree(x);
        for n in &tree.nodes {
            let server = &x.surfaces.access.teller.as_ref().unwrap().server;
            let held = Held::new(server.element((n.id != tree.root().id).then_some(n.id)));
            let [left, top, width, height] = ask!(held, FragmentTable.bounds()).unwrap();
            let Some(((a, b), (c, d))) = n.area else {
                assert_eq!([left, top, width, height], [0.; 4]);
                assert!(is(property(&held, id::OFFSCREEN), Value::Bool(true)));
                continue;
            };
            assert_eq!(
                [left, top, width, height],
                [a + AT.0, b + AT.1, c - a, d - b],
                "{surface}: {}",
                n.name
            );
            let point = ((a + c) / 2., (b + d) / 2.);
            let hit = ask!(root, RootTable.at_point(point.0 + AT.0, point.1 + AT.1)).unwrap();
            let wanted = tree.get(tree.hit(point).unwrap()).unwrap();
            assert_eq!(name(&hit.unwrap()), wanted.name, "{surface}");
        }
    });
    assert!(ask!(root, RootTable.at_point(0., 0.)).unwrap().is_none());
}

/// The patterns of a node, by name.
fn patterns(of: &Held) -> String {
    let mut all = Vec::new();
    for (id, pattern) in Pattern::ALL {
        if ask!(of, SimpleTable.pattern(id)).unwrap().is_some() {
            all.push(format!("{pattern:?}"));
        }
    }
    all.join(" ")
}

#[test]
fn each_role_has_its_type_its_patterns_and_its_properties() {
    let (mut x, _h, root, _desk) = read();
    let looks = |of: &Held| {
        let Some(Value::Int(kind)) = property(of, id::CONTROL_TYPE) else {
            panic!("no type")
        };
        (kind, patterns(of))
    };
    let has = |of: &Held, id: i32, wanted: Value| assert!(is(property(of, id), wanted), "{id}");
    assert_eq!(looks(&root), (id::WINDOW, "Window".into()));
    assert_eq!(looks(&find(&root, "Tabs")), (id::TAB, "Selection".into()));
    let two = step(&find(&root, "Tabs"), win::NavigateDirection_LastChild).unwrap();
    assert_eq!(looks(&two), (id::TAB_ITEM, "SelectionItem".into()));
    has(
        &two,
        id::DESCRIPTION,
        Value::Text("running, shell://".into()),
    );
    has(&two, id::IS_SELECTED, Value::Bool(true));
    has(&two, id::POSITION, Value::Int(2));
    has(&two, id::SET_SIZE, Value::Int(2));
    has(&two, id::ENABLED, Value::Bool(true));
    has(&two, id::FOCUSABLE, Value::Bool(false));
    // λ is a button before the tabs, and says whether the console is in front.
    let console = find(&root, "Console");
    assert_eq!(looks(&console), (id::BUTTON, "Invoke".into()));
    let next = step(&console, win::NavigateDirection_NextSibling).unwrap();
    assert_eq!(name(&next), "Tabs");
    let words = |front| Value::Text(format!("{front}, not started, shell://"));
    has(&console, id::DESCRIPTION, words("not selected"));
    x.select_id(CONSOLE);
    show(&mut x);
    has(&console, id::DESCRIPTION, words("selected"));
    has(&two, id::IS_SELECTED, Value::Bool(false));
    x.select_id(2);
    show(&mut x);
    let circle = find(&root, "Show text");
    assert_eq!(looks(&circle), (id::BUTTON, "Toggle".into()));
    has(&circle, id::TOGGLE_STATE, Value::Int(1));
    has(&circle, id::FOCUSABLE, Value::Bool(true));
    let new = find(&root, "New tab");
    assert_eq!(looks(&new), (id::BUTTON, "Invoke".into()));
    assert!(property(&new, id::TOGGLE_STATE).is_none());
    has(&new, id::ACCELERATOR, Value::Text("Ctrl+Shift+T".into()));
    assert!(property(&two, id::ACCELERATOR).is_none());
    let document = ask!(root, RootTable.focused()).unwrap().unwrap();
    assert_eq!(looks(&document), (id::DOCUMENT, "Text Text2".into()));
    has(
        &document,
        id::LOCALIZED_TYPE,
        Value::Text("terminal".into()),
    );
    has(&document, id::HAS_FOCUS, Value::Bool(true));

    x.terminal_menu(0, (48., 72.), None);
    show(&mut x);
    let menu = step(&root, win::NavigateDirection_LastChild).unwrap();
    assert_eq!(looks(&menu), (id::MENU, String::new()));
    let item = find(&menu, "Find");
    assert_eq!(looks(&item), (id::MENU_ITEM, "Invoke".into()));
    has(&item, id::ACCELERATOR, Value::Text("Ctrl+Shift+F".into()));
    has(&item, id::POSITION, Value::Int(4));
    has(&item, id::SET_SIZE, Value::Int(7));
    let switch = find(&menu, "Row times");
    assert_eq!(looks(&switch), (id::MENU_ITEM, "Toggle".into()));
    has(&switch, id::TOGGLE_STATE, Value::Int(0));
    // Behind the menu a tab is off, though still a tab.
    has(&two, id::ENABLED, Value::Bool(false));
    assert_eq!(looks(&two), (id::TAB_ITEM, "SelectionItem".into()));
    x.surfaces.menu = None;

    x.paste_in_tab(0, "a\nb");
    show(&mut x);
    let question = step(&root, win::NavigateDirection_LastChild).unwrap();
    assert_eq!(looks(&question), (id::WINDOW, "Window".into()));
    has(&question, id::DIALOG, Value::Bool(true));
    assert_eq!(ask!(question, WindowTable.modal()).unwrap(), 1);
    assert_eq!(ask!(question, WindowTable.can_maximise()).unwrap(), 0);
    assert_eq!(tell!(question, WindowTable.close()), INVALID_OPERATION);
    press(&mut x, "Escape", NONE);

    x.surfaces.message = Some("Tab unknown".into());
    show(&mut x);
    let message = find(&root, "Tab unknown");
    assert_eq!(looks(&message), (id::TEXT, String::new()));
    has(&message, id::LIVE, Value::Int(1));
    x.surfaces.message = None;

    x.open_find();
    show(&mut x);
    let field = find(&root, "Find");
    assert_eq!(looks(&field), (id::EDIT, "Value Text Text2".into()));
    has(&field, id::VALID, Value::Bool(true));
    has(&field, id::VALUE, Value::Text(String::new()));
    x.surfaces.find = None;

    x.open_preferences();
    show(&mut x);
    let tree = tree(&x);
    let page = tree.nodes.iter().find(|n| n.role == Role::Page).unwrap();
    assert_eq!(looks(&find(&root, &page.name)).0, id::PANE);
    let setting = tree.nodes.iter().find(|n| n.role == Role::Setting).unwrap();
    let held = find(&root, &setting.name);
    assert_eq!(looks(&held), (id::BUTTON, "Invoke Value".into()));
    has(
        &held,
        id::VALUE,
        Value::Text(setting.value.clone().unwrap()),
    );
    assert_eq!(
        ask!(held, ValueTable.value()).unwrap(),
        *setting.value.as_ref().unwrap()
    );
    assert_eq!(ask!(held, ValueTable.read_only()).unwrap(), 1);
}

#[test]
fn an_action_is_a_message_to_the_event_loop() {
    let (mut x, h, root, desk) = read();
    let document = ask!(root, RootTable.focused()).unwrap().unwrap();
    let id = |x: &Ui, wanted: &str| tree(x).nodes.iter().find(|n| n.name == wanted).unwrap().id;
    let said = |x: &mut Ui, code: i32, wanted: Action, name: &str| {
        assert_eq!(code, S_OK, "{name}");
        let id = id(x, name);
        assert!(waiting(x) == [(id, wanted)], "{name}");
    };
    let code = tell!(find(&root, "one"), ItemTable.select());
    said(&mut x, code, Action::Select, "one");
    let code = tell!(find(&root, "New tab"), InvokeTable.invoke());
    said(&mut x, code, Action::Press, "New tab");
    let code = tell!(find(&root, "Show text"), ToggleTable.toggle());
    said(&mut x, code, Action::Press, "Show text");
    let code = tell!(find(&root, "Menu"), FragmentTable.set_focus());
    said(&mut x, code, Action::Focus, "Menu");
    // It has the keys already.
    assert_eq!(tell!(document, FragmentTable.set_focus()), S_OK);
    assert!(waiting(&mut x).is_empty());
    // One is selected at a time.
    assert_eq!(
        tell!(find(&root, "one"), ItemTable.add()),
        INVALID_OPERATION
    );
    assert_eq!(
        tell!(find(&root, "one"), ItemTable.remove()),
        INVALID_OPERATION
    );

    // The window's own buttons.
    let state = &desk.0.state;
    let (normal, large, small) = (0, 1, 2);
    for (is, wanted, name) in [
        (normal, large, "Maximise"),
        (large, normal, "Maximise"),
        (large, small, "Minimise"),
    ] {
        state.store(is, Ordering::Relaxed);
        let code = tell!(root, WindowTable.set_state(wanted));
        said(&mut x, code, Action::Press, name);
    }
    assert_eq!(ask!(root, WindowTable.state()).unwrap(), large);
    assert_eq!(tell!(root, WindowTable.set_state(large)), S_OK);
    assert!(waiting(&mut x).is_empty());
    assert_eq!(tell!(root, WindowTable.set_state(3)), E_INVALIDARG);
    assert_eq!(ask!(root, WindowTable.can_minimise()).unwrap(), 1);
    let code = tell!(root, WindowTable.close());
    said(&mut x, code, Action::Press, "Close");
    // In the taskbar it has no keys: to come back is to be brought to the front.
    x.focus_lost();
    show(&mut x);
    state.store(small, Ordering::Relaxed);
    let code = tell!(root, WindowTable.set_state(normal));
    let title = tree(&x).root().name.clone();
    said(&mut x, code, Action::Focus, &title);
    state.store(normal, Ordering::Relaxed);
    x.focused = true;

    // A field.
    x.open_find();
    show(&mut x);
    let field = find(&root, "Find");
    let words = wide("ls 界");
    let code = tell!(field, ValueTable.set(words.as_ptr()));
    said(&mut x, code, Action::SetValue("ls 界".into()), "Find");
    assert_eq!(tell!(field, ValueTable.set(std::ptr::null())), E_INVALIDARG);
    let long = wide(&"x".repeat(super::super::MAX_VALUE + 1));
    assert_eq!(tell!(field, ValueTable.set(long.as_ptr())), E_INVALIDARG);
    assert_eq!(ask!(field, ValueTable.read_only()).unwrap(), 0);
    x.surfaces.find = None;

    // The way back through the text.
    feed(&h[1], &mut x, &b"row\r\n".repeat(99));
    show(&mut x);
    let reach = tree(&x)
        .document()
        .unwrap()
        .text
        .as_ref()
        .unwrap()
        .reach
        .unwrap();
    assert_eq!(reach.first + reach.shown, reach.total);
    assert_eq!(patterns(&document), "Scroll Text Text2");
    let (none, back, on) = (2, 0, 3);
    let name = tree(&x).document().unwrap().name.clone();
    let at = tree(&x).document().unwrap().id;
    let mut scrolled = |code: i32, wanted: Motion| {
        assert_eq!(code, S_OK, "{name}");
        assert!(waiting(&mut x) == [(at, Action::Scroll(wanted))]);
    };
    scrolled(
        tell!(document, ScrollTable.scroll(none, back)),
        Motion::PageUp,
    );
    scrolled(
        tell!(document, ScrollTable.scroll(none, on)),
        Motion::PageDown,
    );
    scrolled(
        tell!(document, ScrollTable.scroll(none, 1)),
        Motion::Lines(1),
    );
    scrolled(
        tell!(document, ScrollTable.scroll(none, 4)),
        Motion::Lines(-1),
    );
    scrolled(
        tell!(document, ScrollTable.set_percent(-1., 0.)),
        Motion::Top,
    );
    scrolled(
        tell!(document, ScrollTable.set_percent(-1., 100.)),
        Motion::Bottom,
    );
    let half = (reach.first as f64 / 2.).round() as isize;
    scrolled(
        tell!(document, ScrollTable.set_percent(-1., 50.)),
        Motion::Lines(reach.first as isize - half),
    );
    assert_eq!(
        tell!(document, ScrollTable.scroll(back, none)),
        INVALID_OPERATION
    );
    assert_eq!(tell!(document, ScrollTable.scroll(none, 7)), E_INVALIDARG);
    assert_eq!(
        tell!(document, ScrollTable.set_percent(-1., 101.)),
        E_INVALIDARG
    );
    assert_eq!(
        tell!(document, ScrollTable.set_percent(-1., f64::NAN)),
        E_INVALIDARG
    );
    assert_eq!(tell!(document, ScrollTable.scroll(none, none)), S_OK);
    assert!(waiting(&mut x).is_empty());
    assert_eq!(ask!(document, ScrollTable.down()).unwrap(), 100.);
    let part = reach.shown as f64 * 100. / reach.total as f64;
    assert_eq!(ask!(document, ScrollTable.height()).unwrap(), part);
    assert_eq!(ask!(document, ScrollTable.across()).unwrap(), -1.);
    act(&mut x, Role::Document, &name, Action::Scroll(Motion::Top));
    show(&mut x);
    assert_eq!(ask!(document, ScrollTable.down()).unwrap(), 0.);

    // What is off says so, and nothing is asked for.
    x.open_menu();
    show(&mut x);
    assert_eq!(tell!(find(&root, "one"), ItemTable.select()), DISABLED);
    assert_eq!(
        tell!(find(&root, "New tab"), InvokeTable.invoke()),
        DISABLED
    );
    assert_eq!(
        tell!(find(&root, "Tabs"), InvokeTable.invoke()),
        INVALID_OPERATION
    );
    assert!(waiting(&mut x).is_empty());
}

fn ranges(list: List) -> Vec<Held> {
    match list {
        List::Objects(all) => all,
        _ => panic!("no ranges"),
    }
}

fn words(range: &Held) -> String {
    ask!(range, RangeTable.text(-1)).unwrap()
}

#[test]
fn a_range_of_the_terminal_moves_compares_finds_and_clamps() {
    let (mut x, h, root, _desk) = read();
    feed(
        &h[1],
        &mut x,
        "\x1b[2J\x1b[Hls 界 e\u{301}x\r\nab".as_bytes(),
    );
    show(&mut x);
    let document = ask!(root, RootTable.focused()).unwrap().unwrap();
    let all = ask!(document, TextTable.document()).unwrap().unwrap();
    assert!(words(&all).starts_with("ls 界 e\u{301}x\nab"));
    assert_eq!(ask!(all, RangeTable.text(4)).unwrap(), "ls 界");
    assert_eq!(ask!(all, RangeTable.text(-2)).err(), Some(E_INVALIDARG));
    let visible = ranges(ask!(document, TextTable.visible()).unwrap());
    assert_eq!(visible.len(), 1);
    assert_eq!(
        ask!(all, RangeTable.compare(visible[0].as_theirs())).unwrap(),
        1
    );

    // The caret, as the selection while nothing is selected.
    let mut active = 7;
    let caret = ask!(document, TextTable.caret(flag(&mut active)))
        .unwrap()
        .unwrap();
    assert_eq!((active, words(&caret).as_str()), (1, ""));
    let selection = ranges(ask!(document, TextTable.selection()).unwrap());
    assert_eq!(
        ask!(selection[0], RangeTable.compare(caret.as_theirs())).unwrap(),
        1
    );
    assert_eq!(ask!(document, TextTable.selects()).unwrap(), 1);
    assert_eq!(tell!(caret, RangeTable.expand(win::TextUnit_Line)), S_OK);
    assert_eq!(words(&caret), "ab\n");

    // Units, by their numbers.
    let at = ask!(caret, RangeTable.duplicate()).unwrap().unwrap();
    assert_eq!(
        ask!(at, RangeTable.shift(win::TextUnit_Line, -1)).unwrap(),
        -1
    );
    assert_eq!(words(&at), "ls 界 e\u{301}x\n");
    assert_eq!(words(&caret), "ab\n", "a copy is one of its own");
    for (unit, wanted) in [
        (0, "l"),
        (2, "ls "),
        (3, "ls 界 e\u{301}x\n"),
        (4, "ls 界 e\u{301}x\n"),
    ] {
        assert_eq!(tell!(at, RangeTable.expand(unit)), S_OK);
        assert_eq!(words(&at), wanted);
    }
    for unit in [1, 5, 6] {
        let at = ask!(at, RangeTable.duplicate()).unwrap().unwrap();
        assert_eq!(tell!(at, RangeTable.expand(unit)), S_OK);
        assert_eq!(words(&at), words(&all));
    }
    assert_eq!(tell!(at, RangeTable.expand(7)), E_INVALIDARG);
    assert_eq!(ask!(at, RangeTable.shift(-1, 1)).err(), Some(E_INVALIDARG));

    // Ends.
    let (start, end) = (0, 1);
    let ends = |a: &Held, x, b: &Held, y| ask!(a, RangeTable.compare_ends(x, b.as_theirs(), y));
    assert_eq!(ends(&at, end, &caret, start), Ok(0));
    assert_eq!(ends(&at, start, &caret, start), Ok(-9));
    assert_eq!(ends(&caret, start, &at, start), Ok(9));
    assert_eq!(ends(&at, 2, &caret, start), Err(E_INVALIDARG));
    assert_eq!(ask!(at, RangeTable.shift_end(end, 0, -2)).unwrap(), -2);
    assert_eq!(words(&at), "ls 界 e\u{301}");
    assert_eq!(ask!(at, RangeTable.shift_end(start, 2, 1)).unwrap(), 1);
    assert_eq!(words(&at), "界 e\u{301}");
    // An end that passes the other one takes it along.
    let first = ask!(at, RangeTable.duplicate()).unwrap().unwrap();
    assert_eq!(ask!(first, RangeTable.shift_end(start, 3, 1)).unwrap(), 1);
    let none = ask!(caret, RangeTable.duplicate()).unwrap().unwrap();
    assert_eq!(ask!(none, RangeTable.shift_end(end, 3, -1)).unwrap(), -1);
    assert_eq!(
        ask!(first, RangeTable.compare(none.as_theirs())).unwrap(),
        1
    );
    // Only lent for the question.
    assert_eq!(none.counts(), (2, 1));
    assert_eq!(ask!(at, RangeTable.shift_end(end, 0, -9)).unwrap(), -6);
    assert_eq!(
        (words(&at).as_str(), ends(&at, start, &all, start)),
        ("", Ok(0))
    );
    assert_eq!(
        tell!(at, RangeTable.set_end(end, caret.as_theirs(), end)),
        S_OK
    );
    assert_eq!(words(&at), "ls 界 e\u{301}x\nab\n");
    assert_eq!(
        tell!(at, RangeTable.set_end(start, caret.as_theirs(), end)),
        S_OK
    );
    assert_eq!(words(&at), "");

    // Words.
    let find = |of: &Held, text: &str, back, any| {
        let text = wide(text);
        ask!(of, RangeTable.find(text.as_ptr(), back, any)).map(|r| r.map(|r| words(&r)))
    };
    assert_eq!(find(&all, "AB", 0, 1), Ok(Some("ab".into())));
    assert_eq!(find(&all, "AB", 0, 0), Ok(None));
    assert_eq!(find(&all, "", 0, 0), Err(E_INVALIDARG));
    let null = ask!(all, RangeTable.find(std::ptr::null(), 0, 0));
    assert_eq!(null.err(), Some(E_INVALIDARG));
    assert!(
        ask!(all, RangeTable.find_attribute(1, no_value(), 0))
            .unwrap()
            .is_none()
    );
    assert!(is(
        ask!(all, RangeTable.attribute(id::READ_ONLY)).unwrap(),
        Value::Bool(true)
    ));
    assert!(is(
        ask!(all, RangeTable.attribute(40005)).unwrap(),
        Value::NotSupported
    ));

    // Places: the row of the caret, and what is there.
    let List::Real(place) = ask!(caret, RangeTable.bounds()).unwrap() else {
        panic!("no places")
    };
    let [left, top, width, height] = place[..] else {
        panic!("{place:?}")
    };
    let area = tree(&x).document().unwrap().area.unwrap();
    assert_eq!([left, top], [area.0.0 + AT.0, area.0.1 + 16. + AT.1]);
    assert_eq!([width, height], [16., 16.]);
    let point = windows_sys::Win32::UI::Accessibility::UiaPoint {
        x: left + 9.,
        y: top + 1.,
    };
    let under = ask!(document, TextTable.from_point(point))
        .unwrap()
        .unwrap();
    assert_eq!(ends(&under, start, &caret, start), Ok(1));
    let of = ask!(caret, RangeTable.element()).unwrap().unwrap();
    assert_eq!(runtime_id(&of), runtime_id(&document));

    // Null, somebody else's, and of another element.
    let one = find_field(&mut x, &root);
    assert_eq!(ends(&caret, start, &one, start), Err(E_INVALIDARG));
    assert_eq!(ask!(caret, RangeTable.compare(one.as_theirs())).unwrap(), 0);
    assert_eq!(
        ask!(caret, RangeTable.compare(nobody())).err(),
        Some(E_INVALIDARG)
    );
    assert_eq!(
        ask!(caret, RangeTable.compare(root.as_theirs())).err(),
        Some(E_INVALIDARG)
    );
    assert_eq!(
        ask!(document, TextTable.from_child(nobody())).err(),
        Some(E_INVALIDARG)
    );
    let tab = super::tests::find(&root, "one");
    assert_eq!(
        ask!(document, TextTable.from_child(tab.as_theirs())).err(),
        Some(E_INVALIDARG)
    );
    assert_eq!(tell!(null document, TextTable.document()), E_POINTER);
    assert_eq!(tell!(null caret, RangeTable.shift(0, 1)), E_POINTER);
    assert_eq!(words(&caret), "ab\n", "nothing was done");
    assert_eq!(tell!(caret, RangeTable.select()), S_OK);
    assert_eq!(tell!(caret, RangeTable.into_view(1)), S_OK);

    // The text goes on without the range.
    feed(&h[1], &mut x, b"\x1b[2J\x1b[Hz");
    show(&mut x);
    let now = words(&all);
    assert!(now.starts_with("z\n"), "{now:?}");
    let far = ask!(all, RangeTable.duplicate()).unwrap().unwrap();
    assert_eq!(ask!(far, RangeTable.shift_end(start, 6, 1)).unwrap(), 1);
    feed(&h[1], &mut x, b"\x1b[?1049h\x1b[2J");
    show(&mut x);
    assert_eq!(words(&far), "");
    assert!(ask!(far, RangeTable.shift(0, -1)).unwrap() == -1);
    // Behind another window there is no text to tell of.
    x.focus_lost();
    assert_eq!(ask!(all, RangeTable.text(-1)).err(), Some(GONE));
    assert_eq!(patterns(&document), "");
}

/// A range in the search field, which is open after this.
fn find_field(x: &mut Ui, root: &Held) -> Held {
    x.open_find();
    press(x, "a", NONE);
    show(x);
    let field = find(root, "Find");
    let all = ask!(field, TextTable.document()).unwrap().unwrap();
    assert_eq!(words(&all), "a");
    let List::Real(place) = ask!(all, RangeTable.bounds()).unwrap() else {
        panic!("no place")
    };
    assert_eq!(&place[2..], &[8., 16.]);
    all
}

#[test]
fn the_command_line_stands_in_the_text_of_root() {
    let mut x = root();
    let (window, _desk) = asked(&mut x);
    x.shell
        .as_mut()
        .unwrap()
        .key(EditorKey::Text("ls 界".into()));
    show(&mut x);
    let line = find(&window, "Command line");
    let document = step(&line, win::NavigateDirection_Parent).unwrap();
    let range = ask!(document, TextTable.from_child(line.as_theirs()))
        .unwrap()
        .unwrap();
    assert_eq!(words(&range), "λ ls 界");
    let List::Objects(inside) = ask!(range, RangeTable.children()).unwrap() else {
        panic!("no children")
    };
    assert_eq!(
        inside.iter().map(name).collect::<Vec<_>>(),
        ["Command line"]
    );
    assert_eq!(tell!(range, RangeTable.expand(win::TextUnit_Line)), S_OK);
    assert_eq!(
        ask!(range, RangeTable.shift(win::TextUnit_Line, -1)).unwrap(),
        -1
    );
    let List::Objects(inside) = ask!(range, RangeTable.children()).unwrap() else {
        panic!("no children")
    };
    assert!(inside.is_empty());
    let mut active = 0;
    let caret = ask!(line, TextTable.caret(flag(&mut active)))
        .unwrap()
        .unwrap();
    assert_eq!(ask!(caret, RangeTable.shift_end(0, 2, -1)).unwrap(), -1);
    assert_eq!((active, words(&caret).as_str()), (1, "界"));
}

#[test]
fn a_frame_raises_each_event_once_and_only_for_who_listens() {
    let (mut x, h) = named();
    let (root, desk) = asked(&mut x);
    // The lock of the tab is free whenever something is raised.
    let state = x.surfaces.tabs.as_ref().unwrap().state.clone();
    *desk.0.check.lock().unwrap() = Some(Box::new(move || {
        let (tell, told) = std::sync::mpsc::channel();
        let state = state.clone();
        std::thread::spawn(move || {
            state.with(|_| ());
            let _ = tell.send(());
        });
        told.recv_timeout(Duration::from_secs(20))
            .expect("the tab is locked");
    }));
    let raised = |x: &mut Ui, wanted: &[&str]| {
        show(x);
        assert_eq!(desk.take(), wanted);
        // The same frame again says nothing.
        show(x);
        assert_eq!(desk.take(), [""; 0]);
    };
    raised(
        &mut x,
        &["Window Liminal 修: children", "Document two: focus"],
    );
    let output = |x: &mut Ui, bytes: &[u8]| feed(&h[1], x, bytes);
    // What a key brings is not read out again. What a program writes is.
    output(&mut x, b"l");
    raised(&mut x, &["Document two: text", "Document two: caret"]);
    output(&mut x, "\r\nwrote 界\r\n".as_bytes());
    raised(
        &mut x,
        &[
            "Document two: text",
            "Document two: caret",
            "Document two: says \"wrote 界\"",
        ],
    );
    output(&mut x, &b"y\r\n".repeat(500));
    raised(
        &mut x,
        &[
            "Document two: text",
            "Document two: caret",
            "Document two: says \"much output\" (latest)",
        ],
    );
    output(&mut x, b"\x07");
    raised(&mut x, &["Document two: says \"bell\" (latest)"]);

    x.surfaces.message = Some("Tab unknown".into());
    raised(
        &mut x,
        &["Window Liminal 修: children", "Message Tab unknown: live"],
    );
    x.surfaces.message = None;
    raised(&mut x, &["Window Liminal 修: children"]);

    x.open_find();
    raised(
        &mut x,
        &["Window Liminal 修: children", "Field Find: focus"],
    );
    press(&mut x, "q", NONE);
    show(&mut x);
    let all = desk.take();
    let value = "Field Find: 30045: \"\" -> \"q\"".to_owned();
    assert!(all.contains(&value), "{all:?}");
    assert!(all.contains(&"Field Find: text".into()) && all.contains(&"Field Find: caret".into()));
    press(&mut x, "Escape", NONE);
    show(&mut x);
    desk.take();

    // A tab comes to the front.
    x.select_id(1);
    show(&mut x);
    let all = desk.take();
    for wanted in [
        "Tab one: 30079: false -> true",
        "Tab one: selected",
        "Tab two: 30079: true -> false",
    ] {
        assert!(all.contains(&wanted.into()), "{all:?}");
    }
    assert_eq!(all.last().unwrap(), "Document one: focus");

    // Nobody listens: nothing is raised, and nothing waits for the next one who does.
    desk.0.silent.store(true, Ordering::Relaxed);
    feed(&h[0], &mut x, b"unheard\r\n");
    show(&mut x);
    assert!(desk.take().is_empty());
    assert!(x.surfaces.access.take_changes().is_empty());
    desk.0.silent.store(false, Ordering::Relaxed);
    raised(
        &mut x,
        &["Window Liminal 修: children", "Document one: focus"],
    );
    drop(root);
}

#[test]
fn a_quiet_start_does_not_ask_whether_a_reader_is_listening() {
    let (mut x, _h) = named();
    let desk = Desk::default();
    let server = Arc::new(Server::new(x.access_link(), Box::new(desk.clone())));
    x.surfaces.access.teller = Some(Teller {
        server: server.clone(),
        told: None,
        _hook: None,
    });
    x.surfaces.access.connect();
    show(&mut x);
    assert_eq!(desk.0.listens.load(Ordering::Relaxed), 0);
    let _root = Held::new(server.answer());
    x.surfaces.access.wake();
    show(&mut x);
    assert!(desk.0.listens.load(Ordering::Relaxed) > 0);
}

#[cfg(windows)]
#[test]
fn uiautomationcore_waits_in_the_delay_load_table() {
    let bytes = std::fs::read(std::env::current_exe().unwrap()).unwrap();
    let (now, later) = pe_tables(&bytes).expect("PE import tables");
    let uia = |n: &str| n.eq_ignore_ascii_case("uiautomationcore.dll");
    assert!(later.iter().any(|n| uia(n)), "delay-load {later:?}");
    assert!(now.iter().all(|n| !uia(n)), "mapped at start {now:?}");
}

#[cfg(windows)]
fn pe_tables(bytes: &[u8]) -> Option<(Vec<String>, Vec<String>)> {
    fn number(bytes: &[u8], at: usize) -> Option<u32> {
        Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
    }
    fn place(sections: &[[u32; 3]], address: u32) -> Option<usize> {
        sections.iter().find_map(|[start, size, file]| {
            let inside = address.checked_sub(*start).filter(|i| i < size)?;
            Some(*file as usize + inside as usize)
        })
    }
    fn name(bytes: &[u8], sections: &[[u32; 3]], address: u32) -> Option<String> {
        let rest = bytes.get(place(sections, address)?..)?;
        let end = rest.iter().take(260).position(|b| *b == 0)?;
        let name = std::str::from_utf8(&rest[..end]).ok()?;
        (!name.is_empty()).then(|| name.to_owned())
    }
    fn names(
        bytes: &[u8],
        sections: &[[u32; 3]],
        address: u32,
        size: usize,
        at: usize,
    ) -> Option<Vec<String>> {
        if address == 0 {
            return Some(Vec::new());
        }
        let start = place(sections, address)?;
        let mut found = Vec::new();
        for i in 0..4096 {
            match number(bytes, start + i * size + at)? {
                0 => return Some(found),
                address => found.push(name(bytes, sections, address)?),
            }
        }
        None
    }
    let header = number(bytes, 0x3c)? as usize;
    let count = number(bytes, header + 4)? >> 16;
    let optional = header + 24;
    let size = (number(bytes, header + 20)? & 0xffff) as usize;
    if number(bytes, optional)? & 0xffff != 0x20b
        || number(bytes, optional + 108)? < 14
        || size < 112 + 14 * 8
    {
        return None;
    }
    let mut sections = Vec::new();
    for i in 0..count as usize {
        let at = optional + size + i * 40;
        sections.push([
            number(bytes, at + 12)?,
            number(bytes, at + 16)?,
            number(bytes, at + 20)?,
        ]);
    }
    Some((
        names(bytes, &sections, number(bytes, optional + 112 + 8)?, 20, 12)?,
        names(
            bytes,
            &sections,
            number(bytes, optional + 112 + 13 * 8)?,
            32,
            4,
        )?,
    ))
}

#[test]
fn before_the_first_frame_there_is_a_window_and_after_the_last_there_is_nothing() {
    let (mut x, _h) = named();
    x.surfaces.access.disconnect();
    assert!(!x.surfaces.access.connected());
    let (root, desk) = asked(&mut x);
    // The question asked for the tree. Until it is there the window has nothing to say.
    assert!(x.surfaces.access.connected());
    assert!(is(
        property(&root, id::CONTROL_TYPE),
        Value::Int(id::WINDOW)
    ));
    assert!(step(&root, win::NavigateDirection_FirstChild).is_none());
    assert!(ask!(root, RootTable.focused()).unwrap().is_none());
    assert_eq!(tell!(root, WindowTable.close()), INVALID_OPERATION);
    show(&mut x);
    let tab = find(&root, "one");
    let close = find(&root, "Close one");
    let document = ask!(root, RootTable.focused()).unwrap().unwrap();
    let range = ask!(document, TextTable.document()).unwrap().unwrap();

    // A tab that has closed.
    x.surfaces.remove_tab(1);
    show(&mut x);
    assert_eq!(ask!(tab, SimpleTable.property(id::NAME)).err(), Some(GONE));
    assert_eq!(tell!(close, InvokeTable.invoke()), GONE);

    // From another thread, while the window is at work and after it.
    let there = std::thread::spawn(move || {
        assert_eq!(name(&document), "two");
        assert!(words(&range).ends_with('\n') || !words(&range).is_empty());
        (document, range, tab)
    });
    show(&mut x);
    let (document, range, tab) = there.join().unwrap();
    desk.take();
    drop(x);
    let gone = std::thread::spawn(move || {
        for held in [&root, &document, &tab] {
            assert_eq!(ask!(held, SimpleTable.property(id::NAME)).err(), Some(GONE));
            assert_eq!(ask!(held, SimpleTable.pattern(10000)).err(), Some(GONE));
            assert_eq!(ask!(held, FragmentTable.navigate(3)).err(), Some(GONE));
            assert_eq!(ask!(held, FragmentTable.bounds()).err(), Some(GONE));
            assert_eq!(tell!(held, FragmentTable.set_focus()), GONE);
            assert_eq!(tell!(held, InvokeTable.invoke()), GONE);
        }
        assert_eq!(ask!(root, RootTable.focused()).err(), Some(GONE));
        assert_eq!(ask!(root, WindowTable.state()).err(), Some(GONE));
        assert_eq!(ask!(range, RangeTable.text(-1)).err(), Some(GONE));
        assert_eq!(ask!(range, RangeTable.element()).err(), Some(GONE));
    });
    gone.join().unwrap();
}

#[test]
fn a_fault_in_an_answer_stays_in_it() {
    assert_eq!(guarded(|| Ok(())), S_OK);
    assert_eq!(guarded(|| Err(GONE)), GONE);
    assert_eq!(guarded(|| panic!("a test of the guard")), E_FAIL);
}

#[test]
fn the_window_is_hooked_after_it_opens_and_let_go_before_it_closes() {
    let flat = |s: &str| s.split_whitespace().collect::<String>();
    let window = flat(include_str!("../../../window.rs"));
    assert!(window.contains("self.answer_uia(&window);"));
    let leave = "self.end_subclass.take();self.surfaces.access.leave();self.drop_renderer();";
    assert_eq!(window.matches(leave).count(), 3);
    assert_eq!(window.matches("self.end_subclass.take();").count(), 3);
}
