//! What a page says and what can be used on it, in the order of the document. Wrapped regions
//! share one accessible ID.
use super::super::Xiu;
use super::{
    Key,
    tree::{Action, Allows, Area, Draft, MAX_NAME, Node, Role},
};
use crate::page::{input::Command, reading::Piece};
use lhtml_engine::display_list::Rect;

impl<P: Clone + Send + Sync + 'static> Xiu<P> {
    pub(super) fn html_owner(&self) -> Option<Key> {
        if !self.html_visible() {
            return None;
        }
        let page = self.html.source.as_ref()?.lock().ok()?;
        Some(Key::Html(page.generation(), page.focused()))
    }

    pub(super) fn html_nodes(&self, d: &mut Draft, window: usize) {
        let Some(page) = self.html.source.as_ref().and_then(|s| s.lock().ok()) else {
            return;
        };
        let v = page.viewport();
        let s = f64::from(v.device_pixel_ratio);
        let top = f64::from(self.page_room().0);
        let [x, y] = page.origin().unwrap_or_default();
        let name = match (page.site(), page.own()) {
            (Some(_), true) => "Page not shown",
            (Some(_), false) => "Web page",
            (None, true) => "New tab",
            (None, false) => "Local HTML page",
        };
        let mut root = Node::new(Role::Page, name);
        root.area = Some((
            (0., top),
            (f64::from(v.width) * s, top + f64::from(v.height) * s),
        ));
        root.allows = Allows::SCROLL.when(self.html_ready());
        let key = |id| Key::Html(page.generation(), id);
        let parent = d.add(Some(window), key(None), root);
        let seen = |b: Rect| -> Option<Area> {
            let left = f64::from((b.x - x).max(0.)) * s;
            let right = f64::from((b.x + b.width - x).min(v.width)) * s;
            let up = top + f64::from((b.y - y).max(0.)) * s;
            let down = top + f64::from((b.y + b.height - y).min(v.height)) * s;
            (left < right && up < down).then_some(((left, up), (right, down)))
        };
        let ready = self.html_ready();
        let mut list = parent;
        for piece in page.pieces() {
            let (id, value, password) = match piece {
                Piece::Text {
                    node: id,
                    part,
                    text,
                    place,
                } => {
                    let mut node = Node::new(Role::Label, &text);
                    node.area = seen(place);
                    d.add(
                        Some(parent),
                        Key::HtmlText(page.generation(), id, part),
                        node,
                    );
                    continue;
                }
                Piece::Link {
                    node: id,
                    name,
                    place,
                } => {
                    let mut node = Node::new(Role::Link, &name);
                    node.area = seen(place);
                    node.describe("link");
                    node.allows = Allows::PRESS.when(ready);
                    d.add(Some(parent), key(Some(id)), node);
                    continue;
                }
                Piece::Region {
                    node,
                    value,
                    password,
                } => (node, value, password),
            };
            let mut regions = page.regions().iter().filter(|r| r.node == id);
            let Some(r) = regions.next() else { continue };
            let role = match page.action_role(r).unwrap_or(&r.role) {
                "button" => Role::Button,
                "link" => Role::Link,
                "img" => Role::Image,
                "list" => Role::List,
                "status" => Role::Message,
                "tab" => Role::Tab,
                "tablist" => Role::TabList,
                "menu" => Role::Menu,
                "menuitem" => Role::MenuItem,
                "checkbox" => Role::Switch,
                "radio" => Role::Choice,
                "textbox" => Role::Field,
                "combobox" | "slider" => Role::Setting,
                "listbox" => Role::List,
                _ => Role::Page,
            };
            let mut node = Node::new(role, &r.name);
            match role {
                Role::Switch => node.state.checked = r.selected,
                _ => node.state.selected = r.selected,
            }
            node.state.disabled = page.disabled(r);
            node.state.password = password;
            node.state.expands = r.expanded.is_some();
            node.state.expanded = r.expanded;
            node.describe(match (r.expanded, role) {
                (Some(true), _) => "expanded",
                (Some(false), _) => "collapsed",
                (None, Role::Field) if password => "password field, what is in it is not told",
                (None, Role::Field) if value.is_none() => "text field, its text is not known here",
                (None, Role::Field) => "text field",
                (None, _) => &r.role,
            });
            match (role, value) {
                _ if password => {}
                (Role::Field | Role::Setting, value) => {
                    node.value = value.map(|v| v.chars().take(MAX_NAME).collect());
                }
                // A list has no value of its own.
                (Role::List, Some(picked)) if !picked.is_empty() => {
                    node.describe(&format!("{}, {}", r.role, picked.replace('\n', ", ")));
                }
                _ => {}
            }
            node.allows = match role {
                Role::Button
                | Role::Link
                | Role::MenuItem
                | Role::Switch
                | Role::Field
                | Role::Setting => Allows::PRESS,
                Role::Tab | Role::Choice => Allows::SELECT | Allows::PRESS,
                _ => Allows::NONE,
            }
            .when(ready && !node.state.disabled);
            for r in std::iter::once(r).chain(regions) {
                node.area = match (node.area, seen(page.shown(id, r.bounds))) {
                    (Some(((a, b), (c, d))), Some(((left, up), (right, down)))) => {
                        Some(((a.min(left), b.min(up)), (c.max(right), d.max(down))))
                    }
                    (before, now) => before.or(now),
                };
            }
            let index = d.add(
                Some(if role == Role::Tab { list } else { parent }),
                key(Some(id)),
                node,
            );
            if role == Role::TabList {
                list = index;
            }
        }
    }

    pub(super) fn html_action(
        &mut self,
        generation: u64,
        node: Option<u32>,
        action: &Action,
    ) -> bool {
        if !self.html_ready()
            || !self
                .html
                .source
                .as_ref()
                .and_then(|s| s.lock().ok())
                .is_some_and(|p| p.generation() == generation)
        {
            return false;
        }
        match (node, action) {
            (Some(n), Action::Press | Action::Select) => self.html_send(Command::Activate(n)),
            (None, Action::Scroll(m)) => self.html_send(Command::Scroll(*m)),
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::page::tests::{Folder, written};
    use crate::window::access::{
        act::Step,
        surface_tests::{root, show, tree},
    };
    #[test]
    fn page_commands_and_address_are_spoken_and_closed_nodes_are_retired() {
        let tmp = Folder::new();
        let mut x = root();
        let initial = x.surfaces.access.reader.as_ref().unwrap().ids.len();
        for i in 0..100 {
            x.html.source = Some(written(&tmp.page(&format!("<button>Test {i}</button>"))));
            x.surfaces.page_name = Some("index.html".into());
            show(&mut x);
            assert!(!tree(&x).as_text().contains("index.html"), "not seen");
            x.shell.as_mut().unwrap().set_overlay(false);
            show(&mut x);
            assert!(tree(&x).as_text().contains("Label \"index.html\""));
            assert!(tree(&x).as_text().contains(&format!("Test {i}")));
            x.open_menu();
            show(&mut x);
            for (name, shortcut) in [
                ("Close page", "Ctrl+Shift+H"),
                ("Reload page", "Ctrl+Shift+R"),
            ] {
                let now = tree(&x);
                let item = now.nodes.iter().find(|n| n.name == name).unwrap();
                assert_eq!(item.shortcut, Some(shortcut));
                assert!(item.allows.has(Allows::PRESS));
            }
            x.surfaces.menu = None;
            x.surfaces.page_notice = Some("Cannot open page (empty)   bad.html".into());
            show(&mut x);
            assert!(tree(&x).as_text().contains("Cannot open page"));
            x.end_html();
            show(&mut x);
            assert_eq!(
                x.surfaces.access.reader.as_ref().unwrap().ids.len(),
                initial
            );
        }
    }

    #[test]
    fn controls_of_a_form_have_roles_states_and_actions() {
        let tmp = Folder::new();
        let mut x = root();
        let source = written(&tmp.page(
            "<input aria-label=Name value=secret><input type=checkbox checked aria-label=Agree>
            <input type=radio aria-label=One><select aria-label=Pick><option>A</select>
            <input type=range aria-label=Size><button disabled>Off</button>",
        ));
        source.lock().unwrap().layout([640., 280.], 1.).unwrap();
        x.html.source = Some(source);
        x.shell.as_mut().unwrap().set_overlay(false);
        show(&mut x);
        let now = tree(&x);
        let node = |name: &str| now.nodes.iter().find(|n| n.name == name).unwrap();
        for (name, role, press) in [
            ("Name", Role::Field, true),
            ("Agree", Role::Switch, true),
            ("One", Role::Choice, true),
            ("Pick", Role::Setting, true),
            ("Size", Role::Setting, true),
            ("Off", Role::Button, false),
        ] {
            let n = node(name);
            assert_eq!(
                (n.role, n.allows.has(Allows::PRESS)),
                (role, press),
                "{name}"
            );
            assert_eq!(n.state.disabled, !press, "{name}");
        }
        assert_eq!(node("Agree").state.checked, Some(true));
        assert_eq!(node("One").state.selected, Some(false));
        assert_eq!(node("Pick").state.expanded, Some(false));
        for (name, value) in [("Name", "secret"), ("Pick", "A"), ("Size", "50")] {
            assert_eq!(node(name).value.as_deref(), Some(value), "{name}");
        }
        assert_eq!(
            x.access_step(0, node("Agree").id, Action::Press),
            Step::Done
        );
        assert_eq!(x.access_step(0, node("One").id, Action::Select), Step::Done);
        show(&mut x);
        let after = tree(&x);
        assert_eq!(
            after.get(node("Agree").id).unwrap().state.checked,
            Some(false)
        );
        assert_eq!(
            after.get(node("One").id).unwrap().state.selected,
            Some(true)
        );
    }

    #[test]
    fn a_page_is_read_in_order_and_a_password_only_says_that_it_is_one() {
        let tmp = Folder::new();
        let mut x = root();
        let source = written(&tmp.page(
            "<body style='font:10px/10px x;margin:0'>
            <div style='position:fixed;left:0;bottom:0;width:300px;height:20px'>In the bar</div>
            <p>Read <b>this</b> text, then <a href='https://a.test/'>the <i>link</i></a> now.</p>
            <button>Send <i>it</i></button>
            <p><input type=password aria-label=Key value=hunter22></p>
            <p><input type=password aria-label=Empty></p>
            <p>About <input aria-label=User value=ann> you</p>
            <progress aria-label=Done value=3 max=9></progress>
            <p hidden>Never</p><div style='height:900px'></div><p>Below</p>",
        ));
        source.lock().unwrap().layout([640., 280.], 1.).unwrap();
        x.html.source = Some(source);
        x.shell.as_mut().unwrap().set_overlay(false);
        show(&mut x);
        let told = |x: &Xiu<()>| -> Vec<String> {
            let now = tree(x);
            let page = now.nodes.iter().find(|n| n.role == Role::Page).unwrap();
            let all = page.children.iter().map(|id| now.get(*id).unwrap());
            all.map(|n| format!("{:?} {}", n.role, n.name)).collect()
        };
        assert_eq!(
            told(&x),
            [
                "Label In the bar",
                "Label Read this text, then",
                "Link the link",
                "Label now.",
                "Button Send it",
                "Field Key",
                "Field Empty",
                "Label About",
                "Field User",
                "Label you",
                "Label Done 3",
                "Label Below",
            ]
        );
        let now = tree(&x);
        let node = |name: &str| now.nodes.iter().find(|n| n.name == name).unwrap();
        assert_eq!(node("User").value.as_deref(), Some("ann"));
        assert!(!node("User").state.password);
        // Nothing tells a password from an empty one but the name.
        for name in ["Key", "Empty"] {
            let n = node(name);
            assert!(n.state.password && n.value.is_none(), "{name}");
            assert!(n.line.is_none() && n.glyphs.is_empty() && n.text.is_none());
            assert_eq!(n.description, node("Key").description);
        }
        let words = now.as_text();
        assert!(!words.contains("hunter") && !words.contains('\u{2022}'));

        assert!(node("Below").area.is_none());
        let (bar, text) = (node("In the bar").area, node("now.").area.unwrap());
        assert!(x.html_send(Command::Scroll(crate::tab::scroll::Motion::Lines(-1))));
        show(&mut x);
        let after = tree(&x);
        assert_eq!(after.get(node("In the bar").id).unwrap().area, bar);
        assert_ne!(after.get(node("now.").id).unwrap().area, Some(text));

        // The link takes the focus and is followed after a question.
        let link = node("the link").id;
        assert!(
            x.html_send(Command::Engine(lhtml_engine::elements::Input::Key(
                lhtml_engine::elements::Key::Tab
            )))
        );
        show(&mut x);
        assert_eq!(tree(&x).focus, Some(link));
        assert_eq!(x.access_step(0, link, Action::Press), Step::Done);
        let asked = x.surfaces.menu.as_ref().unwrap();
        assert!(asked.title_lines.iter().any(|line| line.contains("a.test")));
    }

    #[test]
    fn what_a_region_shows_is_told_once() {
        let tmp = Folder::new();
        let mut x = root();
        x.html.source = Some(written(&tmp.page(
            "<a href='https://a.test/'><lm-icon letters=Q title=Head></lm-icon></a>
            <a href='https://b.test/'><lm-icon letters=W title=Way></lm-icon> Onward</a>
            <lm-tabs name=t><lm-tab value=a label=Apple>Red</lm-tab></lm-tabs>",
        )));
        x.shell.as_mut().unwrap().set_overlay(false);
        show(&mut x);
        let now = tree(&x);
        let told = |name: &str, role| {
            let all = now.nodes.iter().filter(|n| n.name == name);
            all.filter(|n| n.role == role).count()
        };
        assert_eq!(told("Apple", Role::Tab), 1);
        assert_eq!(told("Red", Role::Label), 1);
        assert_eq!(told("Head", Role::Link), 1);
        let links = now.nodes.iter().filter(|n| n.role == Role::Link);
        let links: Vec<_> = links.map(|n| n.name.as_str()).collect();
        assert_eq!(links.len(), 3, "{links:?}");
        assert!(links.iter().any(|n| n.contains("Onward")));
        for shown in ["Apple", "Q"] {
            assert_eq!(told(shown, Role::Label), 0, "{shown}");
        }
    }

    #[test]
    fn a_long_paragraph_is_told_whole_and_a_long_page_up_to_a_limit() {
        let tmp = Folder::new();
        let mut x = root();
        let words: String = (0..600).map(|i| format!("w{i} ")).collect();
        let lines = "<p>A line</p>".repeat(5000);
        x.html.source = Some(written(&tmp.page(&format!("<p>{words}</p>{lines}"))));
        x.shell.as_mut().unwrap().set_overlay(false);
        show(&mut x);
        let now = tree(&x);
        let page = now.nodes.iter().find(|n| n.role == Role::Page).unwrap();
        let labels: Vec<_> = now
            .nodes
            .iter()
            .filter(|n| n.role == Role::Label && n.parent == Some(page.id))
            .map(|n| n.name.as_str())
            .collect();
        let long: Vec<_> = labels.iter().take_while(|n| **n != "A line").collect();
        assert!(long.len() > 1 && long.iter().all(|n| n.chars().count() < MAX_NAME));
        let all: Vec<&str> = long.iter().flat_map(|n| n.split(' ')).collect();
        assert_eq!(all.join(" "), words.trim_end());
        assert_eq!(labels.len(), 4096);
        assert!(labels.last().unwrap().contains("too long"));
    }

    #[test]
    fn html_regions_publish_and_invoke_only_on_the_current_surface() {
        let tmp = Folder::new();
        let mut x = root();
        let source=written(&tmp.page("<div style='height:400px'></div><lm-tabs name=fruit><lm-tab value=a>First</lm-tab><lm-tab value=b>Last</lm-tab></lm-tabs><lm-menu title=Tools></lm-menu>"));
        source.lock().unwrap().layout([640., 280.], 1.).unwrap();
        x.html.source = Some(source);
        x.shell.as_mut().unwrap().set_overlay(false);
        show(&mut x);
        let initial = tree(&x);
        let tab = initial
            .nodes
            .iter()
            .find(|n| n.role == Role::Tab && n.name == "b")
            .unwrap();
        assert_eq!(tab.state.selected, Some(false));
        assert!(tab.area.is_none());
        assert!(tab.allows.has(Allows::SELECT));
        assert_eq!(x.access_step(0, tab.id, Action::Select), Step::Done);
        show(&mut x);
        let now = tree(&x);
        let selected = now.get(tab.id).unwrap();
        assert_eq!(selected.state.selected, Some(true));
        assert_eq!(now.focus, Some(tab.id));
        assert!(selected.area.is_some());
        let menu = now.nodes.iter().find(|n| n.name == "Tools").unwrap();
        assert_eq!(menu.state.expanded, Some(false));
        assert_eq!(x.access_step(0, menu.id, Action::Press), Step::Done);
        show(&mut x);
        assert_eq!(tree(&x).get(menu.id).unwrap().state.expanded, Some(true));
        x.shell.as_mut().unwrap().set_overlay(true);
        assert_eq!(x.access_step(0, menu.id, Action::Press), Step::Nothing);
        show(&mut x);
        assert!(tree(&x).get(menu.id).is_none());
    }
}
