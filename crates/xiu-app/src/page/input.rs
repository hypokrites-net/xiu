//! The engine works in document CSS pixels. Keep the viewport, origin and
//! display list together, including between a wheel event and the next click.
use super::*;
use crate::tab::scroll::Motion;
use lhtml_engine::{
    display_list::{AccessibleRegion, Color, DisplayItem, Rect},
    elements::{HostEvent, Input, Key},
};
use url::Url;

pub(crate) const LINE: f32 = 40.;
/// How far a page goes for one notch of the wheel, as in browsers.
pub(crate) const NOTCH: f32 = 100.;

#[derive(Default)]
pub(crate) struct Reply {
    pub changed: bool,
    pub local: Option<loading::Request>,
    pub web: Option<String>,
    pub notice: Option<&'static str>,
    /// What was pressed on a page of Xiu's own. Never from another page.
    pub press: Option<String>,
}

pub(crate) enum Command {
    Engine(Input),
    /// Whole notches of a wheel. The page goes to its new place along a short way.
    Notch(Input),
    Scroll(Motion),
    /// The scroll bar is dragged, so that this height of the document is at the top of the window.
    Drag(f32),
    Back,
    Forward,
    Activate(u32),
    /// The mouse is at this point of the document, or no longer over it. All points are where
    /// something is seen, which for a fixed box is not where the engine has it.
    Hover(Option<[f32; 2]>),
    /// A selection starts at this point of the document.
    Mark([f32; 2]),
    /// It goes on to this one.
    Extend([f32; 2]),
    SelectAll,
    /// What an input method is composing in the focused field, in place of what it was before.
    Compose(String),
    /// The input method is done, and this stays.
    Commit(String),
}

enum PageKey {
    Scroll(Motion),
    Sideways(f32),
}

/// What a key does to the page when what has the focus has no use for it.
fn page_key(key: Key, role: Option<&str>) -> Option<PageKey> {
    let taken = match key {
        Key::Space => role.is_some_and(|r| r != "link"),
        Key::Home | Key::End => {
            matches!(
                role,
                Some("tab" | "menuitem" | "textbox" | "slider" | "combobox" | "listbox")
            )
        }
        Key::Up | Key::Down => matches!(
            role,
            Some("menuitem" | "radio" | "slider" | "combobox" | "listbox")
        ),
        Key::Left | Key::Right => matches!(
            role,
            Some("tab" | "textbox" | "radio" | "slider" | "combobox" | "listbox")
        ),
        Key::PageUp | Key::PageDown => role == Some("listbox"),
        _ => true,
    };
    if taken {
        return None;
    }
    Some(match key {
        Key::Space | Key::PageDown => PageKey::Scroll(Motion::PageDown),
        Key::PageUp => PageKey::Scroll(Motion::PageUp),
        Key::Home => PageKey::Scroll(Motion::Top),
        Key::End => PageKey::Scroll(Motion::Bottom),
        Key::Up => PageKey::Scroll(Motion::Lines(1)),
        Key::Down => PageKey::Scroll(Motion::Lines(-1)),
        Key::Left => PageKey::Sideways(-LINE),
        Key::Right => PageKey::Sideways(LINE),
        _ => return None,
    })
}

pub(super) fn contains(b: Rect, [x, y]: [f32; 2]) -> bool {
    x >= b.x && x < b.x + b.width && y >= b.y && y < b.y + b.height
}

pub(crate) trait Interactive: PageSource {
    fn reload(&self) -> loading::Request;
    fn send(&mut self, command: Command) -> Reply;
    fn regions(&self) -> &[AccessibleRegion];
    fn viewport(&self) -> Viewport;
    fn generation(&self) -> u64;
    fn action_role(&self, region: &AccessibleRegion) -> Option<&'static str>;
    fn disabled(&self, region: &AccessibleRegion) -> bool;
    /// The region that is seen at a point of the document.
    fn hit(&self, at: [f32; 2]) -> Option<u32>;
    /// Where something is seen that the engine has in a place, and that is of this node.
    fn shown(&self, node: u32, place: Rect) -> Rect;
    /// What the page says, in reading order.
    fn pieces(&self) -> Vec<reading::Piece>;
    /// The control or the link that has the focus.
    fn focused(&self) -> Option<u32>;
    /// The host's time, for what a command starts.
    fn set_time(&mut self, now: u64);
    /// Shows the page as it is now, in the host's milliseconds, or as a still when it may not
    /// move. Whether it was drawn again, and when it changes next.
    fn animate(&mut self, moves: bool, now: u64) -> (bool, Option<u64>);
    /// Stays where the page is on its way to another place.
    fn halt(&mut self);
    /// The scroll bar of the window, if the page is taller and lets it be seen.
    fn bar(&self) -> Option<glide::Bar>;
    /// Whether somebody has hold of the bar, which is seen.
    fn hold_bar(&mut self, held: bool);
    /// Whether the mouse is over a link.
    fn over_link(&self) -> bool;
    /// Whether what is typed goes into a field.
    fn typing(&self) -> bool {
        self.regions()
            .iter()
            .any(|r| r.focused && r.role == "textbox")
    }

    /// The text of the selection.
    fn selected(&self) -> Option<String>;
    /// Whether an input method can compose in what has the focus.
    fn composes(&self) -> bool;
    /// The caret of the focused field in the document, or else the field.
    fn caret(&self) -> Option<Rect>;

    /// The title that the document gives itself.
    fn title(&self) -> Option<String>;

    /// Where a page of the web came from. None for a page from a file.
    fn site(&self) -> Option<web::Seen>;

    /// Whether Xiu wrote the page.
    fn own(&self) -> bool;
    /// Another text for a page of Xiu's own.
    fn renew(&mut self, html: &str, generation: u64);
    /// What stands in the field with this `id`.
    fn field(&self, id: &str) -> String;
    /// The `id` of what has the focus.
    fn focused_id(&self) -> Option<String>;
    /// The texts of the rows under the line, on the page of a new tab.
    fn set_rows(&mut self, rows: &[String]);
    /// What a press at this point of a page of Xiu's own would ask for.
    fn press_at(&self, at: [f32; 2]) -> Option<String>;
    /// Show a held control on an own page without moving focus or sending a click.
    fn paint_held(&mut self, at: Option<[f32; 2]>) -> bool;
    /// Whether something on the page has this `id`.
    fn has(&self, id: &str) -> bool;
    /// The parts that are scrolled away from their start, by their `id`.
    fn scrolls(&self) -> Vec<(String, [f32; 2])>;
    fn scroll_to(&mut self, to: &[(String, [f32; 2])]);
    /// Another text in the fields with these `id`s. Only for fields without the focus.
    fn set_fields(&mut self, fields: &[(String, String)]);
    /// The `id` of the element of this node, or of the nearest one around it that has one.
    fn id_of(&self, node: u32) -> Option<String>;
    /// Everything that can be used and has an `id`, with its place, in the order of the page.
    fn ids(&self) -> Vec<(String, Rect)>;
    /// Scrolls to what has the focus.
    fn reveal_focus(&mut self);

    /// The point of the document that is seen at a point of the window, whose page begins `top` pixels down.
    fn point(&self, (x, y): (f64, f64), top: u32) -> [f32; 2] {
        let s = self.viewport().device_pixel_ratio;
        let [left, up] = self.origin().unwrap_or_default();
        [left + x as f32 / s, up + (y as f32 - top as f32) / s]
    }
}

#[derive(Default)]
pub(super) struct Navigation {
    pub(super) back: loading::History,
    pub(super) forward: loading::History,
    pub(super) folds: loading::Folds,
    pub(super) generation: u64,
    form_warned: bool,
    touch_start: Option<u64>,
    held: Option<usize>,
}

impl<T: TextSystem + GlyphRasterizer + Send> Interactive for LocalPage<T> {
    fn regions(&self) -> &[AccessibleRegion] {
        &self.session.rendered().display_list.accessibility
    }
    fn viewport(&self) -> Viewport {
        self.session.viewport()
    }
    fn action_role(&self, region: &AccessibleRegion) -> Option<&'static str> {
        match region.role.as_str() {
            "button" => Some("button"),
            "tab" => Some("tab"),
            "link" => Some("link"),
            "menuitem" => Some("menuitem"),
            "checkbox" | "combobox" | "listbox" | "radio" | "slider" | "textbox" => None,
            _ => {
                let doc = self.session.document();
                let n = doc.node_id(region.node as usize)?;
                doc.ancestors(n).find_map(|a| {
                    if doc.is_html_element(a, "a") && doc.attr(a, "href").is_some() {
                        Some("link")
                    } else if doc.is_html_element(a, "button") {
                        Some("button")
                    } else {
                        None
                    }
                })
            }
        }
    }

    fn disabled(&self, region: &AccessibleRegion) -> bool {
        let doc = self.session.document();
        doc.node_id(region.node as usize)
            .is_some_and(|n| doc.attr(n, "disabled").is_some())
    }

    fn hit(&self, at: [f32; 2]) -> Option<u32> {
        self.region_at(at)
    }

    fn shown(&self, node: u32, place: Rect) -> Rect {
        self.seen(node, place)
    }

    fn pieces(&self) -> Vec<reading::Piece> {
        self.read_pieces()
    }

    fn focused(&self) -> Option<u32> {
        let region = self.regions().iter().find(|r| r.focused).map(|r| r.node);
        region.or_else(|| self.focus().filter(|&n| self.link_of(n) == Some(n)))
    }

    fn set_time(&mut self, now: u64) {
        self.clock.now = now;
    }

    fn animate(&mut self, moves: bool, now: u64) -> (bool, Option<u64>) {
        self.run(moves, now)
    }

    fn halt(&mut self) {
        self.way = None;
    }

    fn bar(&self) -> Option<glide::Bar> {
        self.bar_now()
    }

    fn hold_bar(&mut self, held: bool) {
        self.bar_held = held;
        if held {
            self.way = None;
        }
    }

    fn over_link(&self) -> bool {
        self.hovered().is_some_and(|n| self.link_of(n).is_some())
    }

    fn selected(&self) -> Option<String> {
        let text = self
            .selection
            .as_ref()?
            .text(&self.session.rendered().display_list, &self.widths);
        (!text.is_empty()).then_some(text)
    }

    fn title(&self) -> Option<String> {
        let doc = self.session.document();
        let mut nodes = (0..doc.len()).filter_map(|i| doc.node_id(i));
        let title = nodes.find(|&n| doc.is_html_element(n, "title"))?;
        // As browsers show it: each run of white space is one space.
        let words = doc.text_content(title);
        let words: Vec<_> = words.split_whitespace().collect();
        let title = xiu_term::clean_title(&words.join(" "));
        Some(title.trim().to_owned()).filter(|title| !title.is_empty())
    }

    fn site(&self) -> Option<web::Seen> {
        self.site.as_ref().map(web::Site::seen)
    }

    fn own(&self) -> bool {
        self.own
    }

    fn renew(&mut self, html: &str, generation: u64) {
        self.write_again(html, generation);
    }

    fn field(&self, id: &str) -> String {
        self.field_text(id)
    }

    fn focused_id(&self) -> Option<String> {
        self.focus_id()
    }

    fn set_rows(&mut self, rows: &[String]) {
        self.fill_rows(rows);
    }

    fn press_at(&self, at: [f32; 2]) -> Option<String> {
        self.press_under(at)
    }

    fn paint_held(&mut self, at: Option<[f32; 2]>) -> bool {
        if !self.own {
            return false;
        }
        let doc = self.session.document();
        let next = at.and_then(|[x, y]| {
            let node = self.session.element_at(x, y)?;
            std::iter::once(node)
                .chain(doc.ancestors(node))
                .find(|&n| doc.attr(n, "data-held").is_some() && doc.attr(n, "disabled").is_none())
                .map(|n| n.index())
        });
        let old = self.navigation.held;
        if old == next {
            return false;
        }
        // PointerDown would also transfer keyboard focus. Only restyle the plate.
        let mut doc = doc.clone();
        let mut changed = Vec::new();
        for (id, value) in [(old, "no"), (next, "yes")] {
            if let Some(node) = id.and_then(|i| doc.node_id(i)) {
                doc.set_attribute(node, "data-held", value);
                changed.push(node);
            }
        }
        self.navigation.held = next;
        self.repaint(|engine, session| {
            engine
                .update(session, doc, &changed, &MemoryResolver::new())
                .is_ok()
        })
        .is_ok()
    }

    fn has(&self, id: &str) -> bool {
        self.by_id(id).is_some()
    }

    fn scrolls(&self) -> Vec<(String, [f32; 2])> {
        self.scrolls_by_id()
    }

    fn scroll_to(&mut self, to: &[(String, [f32; 2])]) {
        self.scroll_all(to);
    }

    fn set_fields(&mut self, fields: &[(String, String)]) {
        self.fill_fields(fields);
    }

    fn id_of(&self, node: u32) -> Option<String> {
        let doc = self.session.document();
        let node = doc.node_id(node as usize)?;
        std::iter::once(node)
            .chain(doc.ancestors(node))
            .find_map(|n| doc.attr(n, "id"))
            .map(str::to_owned)
    }

    fn ids(&self) -> Vec<(String, Rect)> {
        let doc = self.session.document();
        let of = |region: &AccessibleRegion| {
            let node = doc.node_id(region.node as usize)?;
            let id = doc.attr(node, "id")?.to_owned();
            Some((id, self.seen(region.node, region.bounds)))
        };
        self.regions().iter().filter_map(of).collect()
    }

    fn reveal_focus(&mut self) {
        if let Some(node) = self.focus() {
            self.reveal(node);
        }
    }

    fn composes(&self) -> bool {
        let doc = self.session.document();
        let secret = self.session.states().focus.is_some_and(|n| {
            doc.attr(n, "type")
                .is_some_and(|t| t.trim().eq_ignore_ascii_case("password"))
        });
        self.typing() && !secret
    }

    fn caret(&self) -> Option<Rect> {
        let field = self
            .regions()
            .iter()
            .find(|r| r.focused && r.role == "textbox")?;
        // The engine paints the caret last but for the outline of what has the focus, and says
        // of neither what it is.
        let caret = match self.session.rendered().display_list.items.as_slice() {
            [
                ..,
                DisplayItem::Rect {
                    rect,
                    color: Color::BLACK,
                    radii: None,
                },
                DisplayItem::Border { rect: outline, .. },
            ] if rect.width == 1. && *outline == field.bounds => Some(*rect),
            _ => None,
        };
        Some(self.seen(field.node, caret.unwrap_or(field.bounds)))
    }

    fn reload(&self) -> loading::Request {
        let (back, forward) = (
            self.navigation.back.clone(),
            self.navigation.forward.clone(),
        );
        let mut request = match &self.site {
            Some(site) => site.again(self.aim(), back, forward),
            None => {
                let url = self.session.document().url().clone();
                loading::Request::local(url, self.aim(), back, forward)
            }
        };
        request.folds = self.navigation.folds.clone();
        // The page of a failure was not where the address leads.
        request.returns = !self.own;
        request
    }

    fn generation(&self) -> u64 {
        self.navigation.generation
    }
    fn send(&mut self, command: Command) -> Reply {
        if self.failed() {
            return Reply::default();
        }
        match attempt(|| self.handle(command)) {
            Ok(Ok(reply)) => reply,
            _ => {
                self.fonts.failed = true;
                log::warn!("{PAGE_STOPPED}");
                Reply {
                    changed: true,
                    ..Default::default()
                }
            }
        }
    }
}

impl<T: TextSystem + GlyphRasterizer + Send> LocalPage<T> {
    /// The nearest place that the page has.
    pub(super) fn within(&self, mut to: [f32; 2]) -> Option<[f32; 2]> {
        let v = self.viewport();
        let size = self.document_size();
        for (axis, span) in [v.width, v.height].into_iter().enumerate() {
            if !to[axis].is_finite() {
                return None;
            }
            to[axis] = to[axis].clamp(0., (size[axis] - span).max(0.));
        }
        Some(to)
    }

    /// Goes to a place at once. It ends the way to another one.
    pub(super) fn pan(&mut self, to: [f32; 2]) -> bool {
        let Some(to) = self.within(to).filter(|to| *to != self.origin) else {
            return false;
        };
        self.way = None;
        self.navigation.touch_start = None;
        self.set_scroll(to);
        true
    }

    /// The same, also if the page is just passing that place.
    fn jump(&mut self, to: [f32; 2]) -> bool {
        self.way = None;
        self.pan(to)
    }

    fn scroll(&mut self, motion: Motion) -> bool {
        let [x, y] = self.aim();
        let h = self.viewport().height;
        let to = match motion {
            Motion::Lines(n) => return self.jump([x, y - n as f32 * LINE]),
            Motion::PageUp => y - h,
            Motion::PageDown => y + h,
            Motion::Top => 0.,
            Motion::Bottom => f32::MAX,
        };
        self.glide([x, to])
    }

    fn bounds(&self, node: u32) -> Option<Rect> {
        let written = match self.regions().iter().find(|r| r.node == node) {
            Some(region) => region.bounds,
            None => {
                let node = self.session.document().node_id(node as usize)?;
                self.session.border_box(node)?
            }
        };
        Some(self.seen(node, written))
    }

    fn reveal(&mut self, node: u32) -> bool {
        // No scrolling brings what stays in place nearer.
        if self.is_fixed(node) {
            return false;
        }
        let Some(b) = self.bounds(node) else {
            return false;
        };
        // Also if it is seen just now: the page may not go on past it.
        self.way = None;
        let v = self.viewport();
        let adjust = |start: f32, len: f32, offset: f32, span: f32| {
            offset.max(start + len - span).min(start)
        };
        self.pan([
            adjust(b.x, b.width, self.origin[0], v.width),
            adjust(b.y, b.height, self.origin[1], v.height),
        ])
    }

    pub(super) fn focus(&self) -> Option<u32> {
        let focus = self.session.states().focus?;
        Some(focus.index() as u32)
    }

    /// What has the focus, in the words of the engine's regions. A link in running text has no
    /// region of its own.
    fn focus_role(&self) -> Option<String> {
        if let Some(region) = self.regions().iter().find(|r| r.focused) {
            return Some(region.role.clone());
        }
        let node = self.focus()?;
        (self.link_of(node) == Some(node)).then(|| "link".into())
    }

    pub(super) fn link_of(&self, node: u32) -> Option<u32> {
        let doc = self.session.document();
        let node = doc.node_id(node as usize)?;
        std::iter::once(node)
            .chain(doc.ancestors(node))
            .find(|&n| doc.is_html_element(n, "a") && doc.attr(n, "href").is_some())
            .map(|n| n.index() as u32)
    }

    /// Gives the engine one event. Whatever it drew again has new tables.
    fn tell(&mut self, input: Input) -> Result<(bool, Vec<HostEvent>), String> {
        let mut events = Vec::new();
        let engine = &mut self.fonts.engine;
        let changed = engine.input(&mut self.session, input, |e| events.push(e));
        if changed {
            self.sync_tables()?;
        }
        Ok((changed, events))
    }

    fn hovered(&self) -> Option<u32> {
        let hover = self.session.states().hover?;
        Some(hover.index() as u32)
    }

    /// The element that is painted topmost at a point.
    fn element_at(&self, x: f32, y: f32) -> Option<u32> {
        let node = self.session.element_at(x, y)?;
        Some(node.index() as u32)
    }

    /// How far each scroll container of the page is scrolled, those at their start left out.
    fn offsets(&self) -> HashMap<u32, (f32, f32)> {
        let doc = self.session.document();
        (0..doc.len())
            .filter_map(|i| doc.node_id(i))
            .map(|n| (n.index() as u32, self.session.scroll_offset(n)))
            .filter(|(_, at)| *at != (0., 0.))
            .collect()
    }

    /// What a wheel left for the page. The engine tells of each container that it moved and
    /// last, in the same words, of the rest.
    fn left_over(
        &self,
        events: &[HostEvent],
        before: &HashMap<u32, (f32, f32)>,
    ) -> Option<[f32; 2]> {
        let (HostEvent::Scroll { target, dx, dy }, moves) = events.split_last()? else {
            return None;
        };
        let moved = target.is_some_and(|n| {
            self.session.scroll_offset(n)
                != before.get(&(n.index() as u32)).copied().unwrap_or_default()
                && !moves
                    .iter()
                    .any(|e| matches!(e, HostEvent::Scroll { target: Some(m), .. } if *m == n))
        });
        (!moved).then_some([*dx, *dy])
    }

    fn sideways(&mut self, by: f32) -> bool {
        let [x, y] = self.aim();
        self.jump([x + by, y])
    }

    fn form_notice(&mut self, reply: &mut Reply) {
        if !std::mem::replace(&mut self.navigation.form_warned, true) {
            reply.notice = Some(match self.site {
                Some(_) => "Forms are not sent. Open the page in your browser for them.",
                None => "Forms are not sent from local pages.",
            });
        }
    }

    fn select(&mut self, selection: Option<select::Selection>) -> bool {
        let changed = self.selection != selection;
        self.selection = selection;
        if changed {
            self.paint_selection();
        }
        changed
    }

    /// The engine has no place for text that is not committed, so it stands in the field and is
    /// taken out again. Only what differs is typed anew.
    fn compose(&mut self, text: &str) -> Result<bool, String> {
        let new: String = text.chars().filter(|c| !c.is_control()).collect();
        let old = std::mem::replace(&mut self.composed, new.clone());
        let same = old
            .chars()
            .zip(new.chars())
            .take_while(|(a, b)| a == b)
            .count();
        let engine = &mut self.fonts.engine;
        let mut changed = false;
        for _ in same..old.chars().count() {
            changed |= engine.input(&mut self.session, Input::Key(Key::Backspace), |_| {});
        }
        let rest: String = new.chars().skip(same).collect();
        if !rest.is_empty() {
            changed |= engine.input(&mut self.session, Input::Text(rest), |_| {});
        }
        if changed {
            self.sync_tables()?;
            self.pan(self.origin);
            if let Some(n) = self.focus() {
                self.reveal(n);
            }
        }
        Ok(changed)
    }

    fn handle(&mut self, command: Command) -> Result<Reply, String> {
        let mut reply = Reply::default();
        let notch = matches!(command, Command::Notch(_));
        // Whatever else the page is told ends a composition, before the focus or the caret moves.
        if !matches!(
            command,
            Command::Compose(_)
                | Command::Commit(_)
                | Command::Hover(_)
                | Command::Scroll(_)
                | Command::Drag(_)
                | Command::Notch(_)
                | Command::Engine(Input::Wheel { .. })
        ) {
            reply.changed = self.compose("")?;
        }
        if matches!(
            command,
            Command::Engine(Input::Pointer { .. } | Input::Key(Key::Escape))
        ) {
            reply.changed |= self.select(None);
        }
        if matches!(command, Command::Mark(_) | Command::SelectAll) {
            self.measure();
        }
        let list = &self.session.rendered().display_list;
        let input = match command {
            Command::Mark(at) => {
                let moved = &self.places.moved;
                let start = select::Selection::start(list, &self.widths, moved, at);
                reply.changed |= self.select(start);
                return Ok(reply);
            }
            Command::Extend(at) => {
                if let Some(selection) = &mut self.selection
                    && selection.extend(list, &self.widths, &self.places.moved, at)
                {
                    self.paint_selection();
                    reply.changed = true;
                }
                return Ok(reply);
            }
            Command::SelectAll => {
                let all = select::Selection::all(list, &self.widths);
                reply.changed |= self.select(all);
                return Ok(reply);
            }
            Command::Drag(y) => {
                reply.changed = self.jump([self.origin[0], y]);
                return Ok(reply);
            }
            Command::Compose(text) => {
                reply.changed = self.compose(&text)?;
                return Ok(reply);
            }
            Command::Commit(text) => {
                reply.changed = self.compose(&text)?;
                self.composed.clear();
                return Ok(reply);
            }
            Command::Scroll(m) => {
                reply.changed |= self.scroll(m);
                return Ok(reply);
            }
            Command::Back | Command::Forward => {
                self.step(matches!(command, Command::Forward), &mut reply)?;
                return Ok(reply);
            }
            Command::Hover(at) => {
                let input = at.map_or(Input::PointerLeave, |[x, y]| Input::PointerMove { x, y });
                reply.changed |= self.tell(input)?.0;
                return Ok(reply);
            }
            Command::Activate(node) => {
                // Scrolling closes a popup. Reveal an offscreen control before
                // opening it and let the engine position its own popup.
                if self.session.open_menu().is_none() {
                    reply.changed |= self.reveal(node);
                }
                let Some(region) = self.regions().iter().find(|r| r.node == node) else {
                    if self.link_of(node) == Some(node) {
                        self.follow(node, &mut reply)?;
                    }
                    return Ok(reply);
                };
                let b = self.seen(node, region.bounds);
                let (x, y) = (b.x + b.width / 2., b.y + b.height / 2.);
                if self.region_at([x, y]) != Some(node) {
                    return Ok(reply);
                }
                Input::Pointer {
                    x,
                    y,
                    secondary: false,
                }
            }
            Command::Engine(i) | Command::Notch(i) => i,
        };
        if let Input::Key(key) = input
            && let Some(motion) = page_key(key, self.focus_role().as_deref())
        {
            // A container that was scrolled or clicked last takes these keys first.
            let (changed, events) = self.tell(input)?;
            reply.changed |= changed;
            if events.is_empty() {
                reply.changed |= match motion {
                    PageKey::Scroll(motion) => self.scroll(motion),
                    PageKey::Sideways(by) => self.sideways(by),
                };
            }
            return Ok(reply);
        }
        let target = match input {
            Input::Pointer {
                x,
                y,
                secondary: false,
            } => {
                reply.changed |= self.tell(Input::PointerMove { x, y })?.0;
                self.hovered()
            }
            Input::Key(Key::Enter) => {
                let field = self.focus().filter(|_| self.own);
                if let Some(asks) = field.and_then(|n| self.asks(n, own::ENTER)) {
                    reply.press = Some(asks);
                    return Ok(reply);
                }
                self.focus()
            }
            Input::Key(Key::Space) if self.own => self.focus(),
            Input::TouchStart { ms, .. } => {
                self.navigation.touch_start = Some(ms);
                None
            }
            // A long one asks for a menu.
            Input::TouchEnd { x, y, ms }
                if self
                    .navigation
                    .touch_start
                    .take()
                    .is_some_and(|start| ms.saturating_sub(start) < 500) =>
            {
                self.element_at(x, y)
            }
            Input::TouchCancel | Input::Blur | Input::Wheel { .. } => {
                self.navigation.touch_start = None;
                None
            }
            _ => None,
        };
        if matches!(input, Input::Blur) {
            reply.changed |= self.tell(Input::PointerLeave)?.0;
        }
        let shows_focus = matches!(
            input,
            Input::Key(_) | Input::Text(_) | Input::Pointer { .. }
        );
        let before = match input {
            Input::Wheel { .. } => Some(self.offsets()),
            _ => None,
        };
        let (changed, events) = self.tell(input)?;
        reply.changed |= changed;
        if changed {
            reply.changed |= self.pan(self.origin);
            if shows_focus
                && let Some(n) = self.focus()
                && self.session.open_menu().is_none()
            {
                reply.changed |= self.reveal(n);
            }
        }
        if let Some(before) = before {
            if let Some([dx, dy]) = self.left_over(&events, &before) {
                let [x, y] = self.aim();
                let to = [x + dx, y + dy];
                reply.changed |= if notch { self.glide(to) } else { self.jump(to) };
            }
            return Ok(reply);
        }
        let mut answered = false;
        for event in events {
            match event {
                HostEvent::Scroll { .. } => continue,
                HostEvent::Fold { node, open, .. } => {
                    self.navigation
                        .folds
                        .record(&self.session, node.index(), open);
                }
                HostEvent::OpenDocumentation(url) if self.site.is_some() => {
                    self.follow_site(&url, false, &mut reply)?;
                }
                HostEvent::OpenDocumentation(url) => reply.web = Some(url),
                HostEvent::Submit { .. } => self.form_notice(&mut reply),
                _ => {}
            }
            answered = true;
        }
        if !answered && let Some(node) = target {
            self.follow(node, &mut reply)?;
        }
        Ok(reply)
    }

    fn asks(&self, node: u32, attribute: &str) -> Option<String> {
        let doc = self.session.document();
        let node = doc.node_id(node as usize)?;
        doc.attr(node, attribute).map(str::to_owned)
    }

    fn follow(&mut self, node: u32, reply: &mut Reply) -> Result<(), String> {
        let doc = self.session.document();
        let Some(node) = doc.node_id(node as usize) else {
            return Ok(());
        };
        if self.own {
            let around = std::iter::once(node).chain(doc.ancestors(node));
            let mut asked = around.filter_map(|n| doc.attr(n, own::PRESS));
            reply.press = asked.next().map(str::to_owned);
            return Ok(());
        }
        for n in std::iter::once(node).chain(doc.ancestors(node)) {
            // The engine sends the form of a button itself, but not when an element of its own
            // inside the button took the click.
            if doc.is_html_element(n, "button") {
                let sends = !doc.attr(n, "type").is_some_and(|t| {
                    ["button", "reset"]
                        .iter()
                        .any(|kind| t.trim().eq_ignore_ascii_case(kind))
                }) && doc.attr(n, "disabled").is_none();
                if sends && doc.ancestors(n).any(|p| doc.is_html_element(p, "form")) {
                    self.form_notice(reply);
                }
                return Ok(());
            }
            if doc.is_html_element(n, "a")
                && let Some(href) = doc.attr(n, "href")
            {
                if href.len() > 2048 {
                    return Ok(());
                }
                if self.site.is_some() {
                    let (href, saved) = (href.to_owned(), doc.attr(n, "download").is_some());
                    return self.follow_site(&href, saved, reply);
                }
                if let Some(fragment) = href.strip_prefix('#') {
                    let name = fragment.to_owned();
                    self.fragment(&name, reply)?;
                } else if let Some(url) = sibling(doc.url(), href) {
                    let back = self.with_here(&self.navigation.back);
                    reply.local = Some(loading::Request::local(url, [0.; 2], back, Vec::new()));
                } else if let xiu_term::links::LinkAction::Open(url) =
                    xiu_term::links::judge(href, false, "")
                {
                    reply.web = Some(url);
                }
                return Ok(());
            }
        }
        Ok(())
    }

    /// A history with this page as its last step, as far as it is seen now. It has an end.
    fn with_here(&self, history: &loading::History) -> loading::History {
        let mut history = history.clone();
        if history.len() == 32 {
            history.remove(0);
        }
        let here = match &self.site {
            Some(site) => &site.here,
            None => self.session.document().url(),
        };
        history.push((here.clone(), self.aim()));
        history
    }

    /// One page back, or forward again.
    fn step(&mut self, forward: bool, reply: &mut Reply) -> Result<(), String> {
        let navigation = &self.navigation;
        let (from, to) = match forward {
            true => (&navigation.forward, &navigation.back),
            false => (&navigation.back, &navigation.forward),
        };
        let mut from = from.clone();
        let Some((url, origin)) = from.pop() else {
            return Ok(());
        };
        let to = self.with_here(to);
        let (back, forward) = if forward { (to, from) } else { (from, to) };
        // A page of the web stays one, and a page from a file never leads there.
        let Some(site) = &mut self.site else {
            let mut request = loading::Request::local(url, origin, back, forward);
            request.returns = true;
            reply.local = Some(request);
            return Ok(());
        };
        if self.own || web::without_fragment(&url) != web::without_fragment(&site.here) {
            let mut request = loading::Request::web(url, origin, back, forward);
            request.returns = true;
            reply.local = Some(request);
            return Ok(());
        }
        // Another part of this same page.
        let part = url.fragment().unwrap_or_default().to_owned();
        site.here = url;
        self.navigation.back = back;
        self.navigation.forward = forward;
        self.fragment(&part, reply)?;
        reply.changed |= self.pan(origin);
        Ok(())
    }

    /// A link on a page of the web: another part or page of the site, or something for the browser, which is asked for.
    fn follow_site(&mut self, href: &str, saved: bool, reply: &mut Reply) -> Result<(), String> {
        let Some(site) = &self.site else {
            return Ok(());
        };
        match web::link(site, self.session.document().base_url(), href, saved) {
            Some(web::Link::Part(url)) => {
                let back = self.with_here(&self.navigation.back);
                self.navigation.back = back;
                self.navigation.forward.clear();
                let part = url.fragment().unwrap_or_default().to_owned();
                if let Some(site) = &mut self.site {
                    site.here = url;
                }
                self.fragment(&part, reply)?;
            }
            Some(web::Link::Page(url)) => {
                let back = self.with_here(&self.navigation.back);
                reply.local = Some(loading::Request::web(url, [0.; 2], back, Vec::new()));
            }
            Some(web::Link::Download(url)) => {
                reply.web = web::for_browser(&url);
                reply.notice = Some(match reply.web {
                    Some(_) => "This is a download. Open it in the browser?",
                    None => web::NOT_FOR_BROWSER,
                });
            }
            Some(web::Link::Elsewhere(url)) => reply.web = web::for_browser(&url),
            None => {}
        }
        Ok(())
    }

    pub(super) fn fragment(&mut self, fragment: &str, reply: &mut Reply) -> Result<(), String> {
        self.way = None;
        // A part that fades in starts to at the page's own time.
        self.catch_up()?;
        let engine = &mut self.fonts.engine;
        let tab = engine.navigate(&mut self.session, fragment);
        if engine.set_fragment(&mut self.session, fragment) || tab {
            self.sync_tables()?;
            reply.changed = true;
        }
        if fragment.is_empty() {
            reply.changed |= self.pan([self.origin[0], 0.]);
        }
        if let Some(target) = self.session.states().target
            && !self.is_fixed(target.index() as u32)
            && let Some(b) = self.bounds(target.index() as u32)
        {
            // An element that is taller than the window is shown from its start.
            reply.changed |= self.pan([self.origin[0], b.y]);
        }
        Ok(())
    }
}

// Reject directories and encoded separators before URL normalization.
// The original local capability is never widened to a parent or another drive.
fn sibling(base: &Url, href: &str) -> Option<Url> {
    let file = href.split('#').next()?;
    let file = file.strip_prefix("./").unwrap_or(file);
    if matches!(file, "" | "." | "..")
        || file.contains(['/', '\\', ':', '%', '?'])
        || file.chars().any(char::is_control)
        || file.trim() != file
    {
        return None;
    }
    let url = base.join(href).ok()?;
    (url.to_file_path().ok()?.parent() == base.to_file_path().ok()?.parent()).then_some(url)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_plain_name_in_the_folder_is_a_sibling() {
        let base = std::env::temp_dir().join("site").join("index.html");
        let base = Url::from_file_path(base).unwrap();
        for href in ["next.html", "./next.html", "next.html#part", "a b.html"] {
            assert!(sibling(&base, href).is_some(), "{href}");
        }
        for href in [
            "",
            "#part",
            ".",
            "..",
            "../next.html",
            "sub/next.html",
            "sub\\next.html",
            "/next.html",
            "//host/next.html",
            "./next.html:stream",
            "next.html?a=b",
            "next%2ehtml",
            "%2e%2e%2fnext.html",
            "https://example.test/",
            "next.html ",
            "next\n.html",
        ] {
            assert!(sibling(&base, href).is_none(), "{href:?}");
        }
    }
}
