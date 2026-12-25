//! One request, one immutable frame. Zero is the synthetic application
//! object above Xiu's window. Real node ids start at one and never recycle.
use super::super::{
    Link, common,
    passage::Passage,
    tree::{Action, Allows, Id, Node, Role, Tree},
};
use super::wire::{Bytes, Message, PROPS, bad};
use crate::tab::scroll::Motion;
use std::io::Result;

pub(super) const ROOT: &str = "/org/a11y/atspi/accessible/root";
const PREFIX: &str = "/org/a11y/atspi/accessible/";
const NULL: &str = "/org/a11y/atspi/null";
pub(super) const CACHE: &str = "/org/a11y/atspi/cache";
const ACCESS: &str = "org.a11y.atspi.Accessible";
const APP: &str = "org.a11y.atspi.Application";
const COMPONENT: &str = "org.a11y.atspi.Component";
const ACTION: &str = "org.a11y.atspi.Action";
const TEXT: &str = "org.a11y.atspi.Text";
const EDITABLE: &str = "org.a11y.atspi.EditableText";
const SELECTION: &str = "org.a11y.atspi.Selection";
const VALUE: &str = "org.a11y.atspi.Value";

pub(super) fn path(id: Id) -> String {
    if id == 0 {
        ROOT.into()
    } else {
        format!("{PREFIX}{id}")
    }
}
pub(super) struct App {
    pub name: String,
    pub desktop: (String, String),
    pub id: i32,
}
pub(super) struct View<'a> {
    pub app: &'a App,
    pub tree: &'a Tree,
    pub origin: Option<(i32, i32)>,
    pub link: &'a Link,
}
pub(super) fn index(t: &Tree, n: &Node) -> i32 {
    if n.id == 0 {
        return -1;
    }
    common::parent(t, n)
        .and_then(|p| p.children.iter().position(|i| *i == n.id))
        .unwrap_or(0) as i32
}

fn role(t: &Tree, n: &Node) -> (u32, &'static str) {
    match n.role {
        Role::Window if n.id == 0 => (75, "application"),
        Role::Window => (23, "frame"),
        Role::Dialog => (16, "dialog"),
        Role::Switch if common::menu_switch(t, n) => (8, "check menu item"),
        Role::Switch => (62, "toggle button"),
        Role::Button | Role::Setting => (43, "push button"),
        Role::Link => (88, "link"),
        Role::Image => (27, "image"),
        Role::List => (31, "list"),
        Role::TabList => (38, "page tab list"),
        Role::Tab => (37, "page tab"),
        Role::Document => (60, "terminal"),
        Role::Field if n.state.password => (40, "password text"),
        Role::Field => (79, "entry"),
        Role::Menu => (33, "menu"),
        Role::MenuItem => (35, "menu item"),
        Role::Page if n.text.is_some() => (94, "document text"),
        Role::Page => (39, "panel"),
        Role::Choice => (44, "radio button"),
        Role::Label => (29, "label"),
        Role::Message => (101, "notification"),
    }
}

pub(super) fn states(t: &Tree, n: &Node) -> [(u32, &'static str, bool); 22] {
    let s = n.state;
    let focus = t.focus == Some(n.id);
    let visible = n.area.is_some();
    let edit = n.allows.has(Allows::SET_VALUE);
    [
        (
            1,
            "active",
            n.role == Role::Window && n.id != 0 && t.focus.is_some(),
        ),
        (3, "busy", s.busy),
        (4, "checked", s.checked == Some(true)),
        (7, "editable", edit),
        (8, "enabled", !s.disabled),
        (9, "expandable", s.expands),
        (10, "expanded", s.expanded == Some(true)),
        (11, "focusable", focus || n.allows.has(Allows::FOCUS)),
        (12, "focused", focus),
        (16, "modal", s.modal),
        (17, "multi-line", n.text.is_some()),
        (22, "selectable", s.selected.is_some()),
        (23, "selected", s.selected == Some(true)),
        (24, "sensitive", !s.disabled),
        (25, "showing", visible),
        (26, "single-line", n.line.is_some()),
        (30, "visible", visible),
        (36, "invalid-entry", s.failed),
        (38, "selectable-text", n.text.is_some() || n.line.is_some()),
        (41, "checkable", s.checked.is_some()),
        // What says whether it is open opens in place or has its menu in the tree.
        (42, "has-popup", s.expands && s.expanded.is_none()),
        (
            43,
            "read-only",
            n.text.is_some() || n.line.is_some() && !edit,
        ),
    ]
}
fn state_set(b: &mut Bytes, t: &Tree, n: &Node) {
    let mut bits = 0u64;
    for (bit, _, on) in states(t, n) {
        if on {
            bits |= 1 << bit
        }
    }
    b.array(4, |b| {
        b.u(bits as u32);
        b.u((bits >> 32) as u32)
    })
}

fn actions(n: &Node) -> Vec<(&'static str, Action)> {
    let mut a = Vec::new();
    for (name, act) in [
        ("click", Action::Press),
        ("select", Action::Select),
        ("focus", Action::Focus),
        ("page up", Action::Scroll(Motion::PageUp)),
        ("page down", Action::Scroll(Motion::PageDown)),
        ("top", Action::Scroll(Motion::Top)),
        ("bottom", Action::Scroll(Motion::Bottom)),
    ] {
        if n.allows.has(act.kind()) {
            a.push((name, act))
        }
    }
    a
}
fn interfaces(t: &Tree, n: &Node) -> Vec<&'static str> {
    if n.id == 0 {
        return vec![ACCESS, APP];
    }
    let mut list = vec![ACCESS, COMPONENT];
    if !actions(n).is_empty() {
        list.push(ACTION)
    }
    for (offered, i) in [
        (common::has_text(n), TEXT),
        (n.allows.has(Allows::SET_VALUE), EDITABLE),
        (common::selection_container(t, n), SELECTION),
        (common::value(n).is_some(), VALUE),
    ] {
        if offered {
            list.push(i)
        }
    }
    list
}
fn names(b: &mut Bytes, t: &Tree, n: &Node) {
    b.array(4, |b| {
        for i in interfaces(t, n) {
            b.string(i)
        }
    })
}

const PROPERTIES: &[(&str, &[(&str, &str)])] = &[
    (
        ACCESS,
        &[
            ("Name", "s"),
            ("Description", "s"),
            ("Parent", "(so)"),
            ("ChildCount", "i"),
            ("Locale", "s"),
            ("AccessibleId", "s"),
            ("HelpText", "s"),
        ],
    ),
    (
        APP,
        &[
            ("ToolkitName", "s"),
            ("Version", "s"),
            ("ToolkitVersion", "s"),
            ("AtspiVersion", "s"),
            ("InterfaceVersion", "u"),
            ("Id", "i"),
        ],
    ),
    (TEXT, &[("CharacterCount", "i"), ("CaretOffset", "i")]),
    (ACTION, &[("NActions", "i")]),
    (SELECTION, &[("NSelectedChildren", "i")]),
    (
        VALUE,
        &[
            ("MinimumValue", "d"),
            ("MaximumValue", "d"),
            ("MinimumIncrement", "d"),
            ("CurrentValue", "d"),
            ("Text", "s"),
        ],
    ),
    (COMPONENT, &[]),
    (EDITABLE, &[]),
];
impl View<'_> {
    fn object(&self, b: &mut Bytes, id: Option<Id>) {
        if let Some(id) = id {
            b.object(&self.app.name, &path(id))
        } else {
            b.object("", NULL)
        }
    }
    fn parent(&self, b: &mut Bytes, n: &Node) {
        if n.id == 0 {
            b.object(&self.app.desktop.0, &self.app.desktop.1)
        } else {
            self.object(b, Some(n.parent.unwrap_or(0)))
        }
    }
    pub fn item(&self, b: &mut Bytes, n: &Node) {
        self.object(b, Some(n.id));
        self.object(b, Some(0));
        self.parent(b, n);
        b.i(index(self.tree, n));
        b.i(n.children.len() as i32);
        names(b, self.tree, n);
        b.string(&n.name);
        b.u(role(self.tree, n).0);
        b.string(&n.description);
        state_set(b, self.tree, n)
    }
    fn property(&self, b: &mut Bytes, n: &Node, key: &str) {
        match key {
            "Name" => b.string(&n.name),
            "Description" => b.string(&n.description),
            "HelpText" => b.string(""),
            "Parent" => self.parent(b, n),
            "ChildCount" => b.i(n.children.len() as i32),
            "AccessibleId" => b.string(&n.id.to_string()),
            "Locale" => b.string("C"),
            "ToolkitName" => b.string("Xiu"),
            "Version" | "ToolkitVersion" => b.string(xiu_command::VERSION),
            "AtspiVersion" => b.string("2.1"),
            "Id" => b.i(self.app.id),
            "NActions" => b.i(actions(n).len() as i32),
            "NSelectedChildren" => b.i(common::selected(self.tree, n).len() as i32),
            "CharacterCount" => b.i(Passage::of(n).map_or(0, |p| p.len as i32)),
            "CaretOffset" => b.i(Passage::of(n)
                .and_then(|p| p.caret)
                .map_or(-1, |v| v as i32)),
            "Text" => b.string(common::value(n).unwrap_or_default()),
            "CurrentValue" | "MinimumValue" | "MaximumValue" => b.double(
                common::value(n)
                    .and_then(|s| s.parse::<f64>().ok())
                    .filter(|x| x.is_finite())
                    .unwrap_or(0.),
            ),
            "MinimumIncrement" => b.double(0.),
            _ => b.u(1),
        }
    }
    fn properties(&self, q: &Message, n: &Node) -> Result<Message> {
        let mut c = q.cursor();
        let get = match (q.member.as_str(), q.signature.as_str()) {
            ("Get", "ss") => true,
            ("GetAll", "s") => false,
            ("Set", "ssv") => return Ok(q.failure("PropertyReadOnly")),
            _ => return Ok(q.failure("UnknownMethod")),
        };
        let interface = c.string()?;
        if !interfaces(self.tree, n).contains(&interface) {
            return Ok(q.failure("UnknownInterface"));
        }
        let props = PROPERTIES
            .iter()
            .find(|(i, _)| *i == interface)
            .ok_or_else(bad)?
            .1;
        let list = props
            .iter()
            .copied()
            .chain((interface != APP).then_some(("version", "u")));
        let mut m = q.answer(if get { "v" } else { "a{sv}" });
        if get {
            let key = c.string()?;
            let Some((_, sig)) = list.into_iter().find(|(k, _)| *k == key) else {
                return Ok(q.failure("UnknownProperty"));
            };
            m.body.sig(sig);
            self.property(&mut m.body, n, key)
        } else {
            m.body.array(8, |b| {
                for (k, sig) in list {
                    b.align(8);
                    b.string(k);
                    b.sig(sig);
                    self.property(b, n, k)
                }
            })
        }
        Ok(m)
    }

    pub fn answer(&self, q: &Message) -> Result<Message> {
        let t = self.tree;
        let mut app = Node::new(Role::Window, "Xiu");
        app.children.push(t.root().id);
        let mut c = q.cursor();
        let mut m = q.answer("");
        let b = &mut m.body;
        let iface = q.interface.as_str();
        if q.path == CACHE
            && iface == "org.a11y.atspi.Cache"
            && q.member == "GetItems"
            && q.signature.is_empty()
        {
            b.array(8, |b| {
                self.item(b, &app);
                for node in &t.nodes {
                    self.item(b, node)
                }
            });
            m.signature = "a((so)(so)(so)iiassusau)".into();
            return Ok(m);
        }
        let n = if q.path == ROOT {
            &app
        } else if let Some(n) = q
            .path
            .strip_prefix(PREFIX)
            .and_then(|v| v.parse().ok())
            .and_then(|id| t.get(id))
            .filter(|n| path(n.id) == q.path)
        {
            n
        } else {
            return Ok(q.failure("UnknownObject"));
        };
        if iface == PROPS {
            return self.properties(q, n);
        }
        if iface == "org.freedesktop.DBus.Peer" && q.member == "Ping" && q.signature.is_empty() {
            return Ok(m);
        }
        if !interfaces(t, n).contains(&iface) {
            return Ok(q.failure("UnknownMethod"));
        }
        let method = q.member.as_str();
        let sig = q.signature.as_str();
        let child = |i: i32| n.children.get(i as usize).copied();
        let ask = |id, act| self.link.ask(id, act).is_ok();
        let key = n.shortcut.unwrap_or("");
        m.signature = match (iface, method, sig) {
            (ACCESS, "GetRole", "") => {
                b.u(role(t, n).0);
                "u"
            }
            (ACCESS, "GetRoleName" | "GetLocalizedRoleName", "") => {
                b.string(role(t, n).1);
                "s"
            }
            (ACCESS, "GetState", "") => {
                state_set(b, t, n);
                "au"
            }
            (ACCESS, "GetChildren", "") => {
                b.array(8, |b| {
                    for &id in &n.children {
                        self.object(b, Some(id))
                    }
                });
                "a(so)"
            }
            (ACCESS, "GetChildAtIndex", "i") => {
                self.object(b, child(c.i()?));
                "(so)"
            }
            (ACCESS, "GetIndexInParent", "") => {
                b.i(index(t, n));
                "i"
            }
            (ACCESS, "GetApplication", "") => {
                self.object(b, Some(0));
                "(so)"
            }
            (ACCESS, "GetInterfaces", "") => {
                names(b, t, n);
                "as"
            }
            (ACCESS, "GetRelationSet", "") => {
                b.array(8, |_| {});
                "a(ua(so))"
            }
            (ACCESS, "GetAttributes", "") => {
                b.array(8, |b| {
                    if n.state.ended {
                        b.string("ended");
                        b.string("true")
                    }
                });
                "a{ss}"
            }
            (APP, "GetLocale", "u") => {
                b.string("C");
                "s"
            }
            (APP, "GetApplicationBusAddress", "") => {
                b.string("");
                "s"
            }
            (COMPONENT, "GrabFocus", "") => {
                b.u(ask(n.id, Action::Focus).into());
                "b"
            }
            (COMPONENT, "GetLayer", "") => {
                b.u(if n.role == Role::Window { 7 } else { 3 });
                "u"
            }
            (COMPONENT, "GetMDIZOrder", "") => {
                b.0.extend([0, 0]);
                "n"
            }
            (COMPONENT, "GetAlpha", "") => {
                b.double(1.);
                "d"
            }
            (COMPONENT, "GetAccessibleAtPoint" | "Contains", "iiu") => {
                let point = self.point(n, c.i()?, c.i()?, c.u()?);
                if method == "Contains" {
                    b.u(point
                        .zip(n.area)
                        .is_some_and(|((x, y), ((l, t), (r, b)))| {
                            l <= x && x < r && t <= y && y < b
                        })
                        .into());
                    "b"
                } else {
                    let hit = point.and_then(|p| t.hit(p)).filter(|&id| {
                        let mut at = t.get(id);
                        while let Some(a) = at {
                            if a.id == n.id {
                                return true;
                            }
                            at = common::parent(t, a)
                        }
                        false
                    });
                    self.object(b, hit);
                    "(so)"
                }
            }
            (COMPONENT, "GetSize", "") => {
                let [_, _, w, h] = self.rect(n, n.area, 1);
                b.i(w);
                b.i(h);
                "ii"
            }
            (COMPONENT, "GetPosition" | "GetExtents", "u") => {
                let [x, y, w, h] = self.rect(n, n.area, c.u()?);
                b.i(x);
                b.i(y);
                if method == "GetPosition" {
                    "ii"
                } else {
                    b.i(w);
                    b.i(h);
                    "(iiii)"
                }
            }
            (ACTION, "GetActions", "") => {
                b.array(8, |b| {
                    for (name, _) in actions(n) {
                        b.align(8);
                        b.string(name);
                        b.string(&n.description);
                        b.string(key)
                    }
                });
                "a(sss)"
            }
            (
                ACTION,
                "GetName" | "GetDescription" | "GetLocalizedName" | "GetKeyBinding" | "DoAction",
                "i",
            ) => {
                let a = actions(n);
                let action = a.get(c.i()? as usize);
                if method == "DoAction" {
                    b.u(action.is_some_and(|(_, act)| ask(n.id, act.clone())).into());
                    "b"
                } else {
                    let Some((name, _)) = action else {
                        return Ok(q.failure("InvalidArgs"));
                    };
                    b.string(match method {
                        "GetKeyBinding" => key,
                        "GetDescription" => &n.description,
                        _ => name,
                    });
                    "s"
                }
            }
            (SELECTION, "GetSelectedChild", "i") => {
                self.object(b, common::selected(t, n).get(c.i()? as usize).copied());
                "(so)"
            }
            (SELECTION, "SelectChild" | "IsChildSelected", "i") => {
                b.u(child(c.i()?)
                    .is_some_and(|id| {
                        if method == "SelectChild" {
                            ask(id, Action::Select)
                        } else {
                            common::selected(t, n).contains(&id)
                        }
                    })
                    .into());
                "b"
            }
            (SELECTION, "DeselectChild" | "DeselectSelectedChild", "i")
            | (SELECTION, "SelectAll" | "ClearSelection", "") => {
                b.u(0);
                "b"
            }
            (EDITABLE, "SetTextContents", "s") => {
                let text = c.string()?;
                b.u((!text.chars().any(char::is_control)
                    && ask(n.id, Action::SetValue(text.into())))
                .into());
                "b"
            }
            (TEXT, _, _) => return self.text(q, n),
            _ => return Ok(q.failure("UnknownMethod")),
        }
        .into();
        Ok(m)
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::{Key, tree::Draft};
    use super::*;

    #[test]
    fn a_password_field_has_a_role_of_its_own_and_no_value() {
        let mut draft = Draft::default();
        let mut secret = Node::new(Role::Field, "Key");
        secret.state.password = true;
        let window = draft.add(None, Key::Window, Node::new(Role::Window, "w"));
        draft.add(Some(window), Key::Input, secret);
        let mut next = 0;
        let tree = draft.build(|_| {
            next += 1;
            next
        });
        let node = tree.get(2).unwrap();
        assert_eq!(role(&tree, node), (40, "password text"));
        assert!(!interfaces(&tree, node).contains(&VALUE));
    }
}
