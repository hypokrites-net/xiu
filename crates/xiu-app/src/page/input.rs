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

#[derive(Default)]
pub(crate) struct Reply {
    pub changed: bool,
    pub local: Option<loading::Request>,
    pub web: Option<String>,
    pub notice: Option<&'static str>,
}

pub(crate) enum Command {
    Engine(Input),
    Scroll(Motion),
    Back,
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

    fn point(&self, (x, y): (f64, f64)) -> [f32; 2] {
        let s = self.viewport().device_pixel_ratio;
        let top = xiu_core::grid::margins(f64::from(s)).top;
        let [left, up] = self.origin().unwrap_or_default();
        [left + x as f32 / s, up + (y as f32 - top as f32) / s]
    }
}

/// Where on the page an event is.
fn point_of(input: &mut Input) -> Option<(&mut f32, &mut f32)> {
    match input {
        Input::Pointer { x, y, .. }
        | Input::PointerMove { x, y }
        | Input::PointerDown { x, y }
        | Input::PointerUp { x, y }
        | Input::TouchStart { x, y, .. }
        | Input::TouchMove { x, y }
        | Input::TouchEnd { x, y, .. }
        | Input::Wheel { x, y, .. } => Some((x, y)),
        _ => None,
    }
}

#[derive(Default)]
pub(super) struct Navigation {
    pub(super) back: Vec<(Url, [f32; 2])>,
    pub(super) folds: loading::Folds,
    pub(super) generation: u64,
    form_warned: bool,
    touch_start: Option<u64>,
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

    fn over_link(&self) -> bool {
        let over = self.places.pointed.or_else(|| self.hovered());
        over.is_some_and(|n| self.link_of(n).is_some())
    }

    fn selected(&self) -> Option<String> {
        let text = self
            .selection
            .as_ref()?
            .text(&self.session.rendered().display_list, &self.widths);
        (!text.is_empty()).then_some(text)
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
        let mut request = loading::Request::local(
            self.session.document().url().clone(),
            self.origin,
            self.navigation.back.clone(),
        );
        request.folds = self.navigation.folds.clone();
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
    pub(super) fn pan(&mut self, mut to: [f32; 2]) -> bool {
        let v = self.viewport();
        let size = self.document_size();
        for (axis, span) in [v.width, v.height].into_iter().enumerate() {
            if !to[axis].is_finite() {
                return false;
            }
            to[axis] = to[axis].clamp(0., (size[axis] - span).max(0.));
        }
        if self.origin == to {
            return false;
        }
        self.navigation.touch_start = None;
        self.set_scroll(to);
        true
    }

    fn scroll(&mut self, motion: Motion) -> bool {
        let [x, y] = self.origin;
        let h = self.viewport().height;
        self.pan([
            x,
            match motion {
                Motion::Lines(n) => y - n as f32 * LINE,
                Motion::PageUp => y - h,
                Motion::PageDown => y + h,
                Motion::Top => 0.,
                Motion::Bottom => f32::MAX,
            },
        ])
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

    /// Gives the engine one event, where it has what is seen there. Whatever it drew again has
    /// new tables.
    fn tell(&mut self, mut input: Input) -> Result<(bool, Vec<HostEvent>), String> {
        let mut behind = false;
        if let Some((x, y)) = point_of(&mut input) {
            let place = self.place([*x, *y]);
            [*x, *y] = place.at;
            behind = place.behind;
        }
        let (engine, session) = (&mut self.fonts.engine, &mut self.session);
        if behind {
            // The engine has a box here that is seen elsewhere, and finds what is behind it only
            // on a page that it scrolled itself.
            engine.scroll_page(session, self.origin[0], self.origin[1]);
            let (left, top) = session.page_box().position;
            if let Some((x, y)) = point_of(&mut input) {
                *x -= left;
                *y -= top;
            }
        }
        let mut events = Vec::new();
        let changed = engine.input(session, input, |e| events.push(e));
        if behind {
            engine.scroll_page(session, 0., 0.);
        }
        if changed || behind {
            self.sync_tables()?;
        }
        Ok((changed, events))
    }

    fn hovered(&self) -> Option<u32> {
        let hover = self.session.states().hover?;
        Some(hover.index() as u32)
    }

    /// The element at a point, clips and layers taken into account. The pointer stays there
    /// unless it is a finger.
    fn under(&mut self, x: f32, y: f32, finger: bool) -> Result<(bool, Option<u32>), String> {
        let (mut changed, _) = self.tell(Input::PointerMove { x, y })?;
        let node = self.hovered();
        if finger {
            changed |= self.tell(Input::PointerLeave)?.0;
        }
        Ok((changed, node))
    }

    /// What is seen at a point of a fixed box, when the engine finds something under the box.
    fn covered(&mut self, x: f32, y: f32) -> Result<(bool, Option<u32>), String> {
        let place = self.place([x, y]);
        if !place.is_fixed() {
            return Ok((false, None));
        }
        let mut changed = self.tell(Input::PointerMove { x, y })?.0;
        if self.hovered().is_some_and(|n| self.is_fixed(n)) {
            return Ok((changed, None));
        }
        changed |= self.tell(Input::PointerLeave)?.0;
        Ok((changed, self.fixed_at(&place)))
    }

    /// Clicks a control that the engine does not find at its place, as the keys would. What
    /// that leaves to be done is the key to press, if any.
    fn reach(&mut self, node: u32) -> Result<Option<Key>, String> {
        let doc = self.session.document();
        let Some(n) = doc.node_id(node as usize) else {
            return Ok(None);
        };
        let target = std::iter::once(n)
            .chain(doc.ancestors(n))
            .map(|n| n.index() as u32)
            .find_map(|n| self.regions().iter().find(|r| r.node == n));
        let Some((target, role)) = target.map(|r| (r.node, r.role.clone())) else {
            return Ok(None);
        };
        // Each stop lays something out. A bar is seldom far from the start of a page.
        const STOPS: usize = 256;
        let first = self.focus();
        for _ in 0..STOPS {
            if self.focus() == Some(target) {
                break;
            }
            self.tell(Input::Key(Key::Tab))?;
            if self.focus() == first || self.focus().is_none() {
                break;
            }
        }
        if self.focus() != Some(target) {
            return Ok(None);
        }
        Ok(match role.as_str() {
            "button" | "tab" | "link" | "menuitem" => Some(Key::Enter),
            "checkbox" | "radio" | "combobox" => Some(Key::Space),
            _ => None,
        })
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
        self.pan([self.origin[0] + by, self.origin[1]])
    }

    fn form_notice(&mut self, reply: &mut Reply) {
        if !std::mem::replace(&mut self.navigation.form_warned, true) {
            reply.notice = Some("Forms are not sent from local pages.");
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
        // Whatever else the page is told ends a composition, before the focus or the caret moves.
        if !matches!(
            command,
            Command::Compose(_)
                | Command::Commit(_)
                | Command::Hover(_)
                | Command::Scroll(_)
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
            Command::Back => {
                let mut back = self.navigation.back.clone();
                if let Some((url, origin)) = back.pop() {
                    reply.local = Some(loading::Request::local(url, origin, back));
                }
                return Ok(reply);
            }
            Command::Hover(at) => {
                // Finding what is behind a box draws the page twice: too much for every move.
                let at = at.filter(|&at| !self.place(at).behind);
                let before = self.places.pointed.take();
                if let Some(at) = at
                    && before.is_some()
                {
                    // Asking the engine lights up what is under the box, and puts it out again.
                    let place = self.place(at);
                    if place.is_fixed() && self.fixed_at(&place) == before {
                        self.places.pointed = before;
                        return Ok(reply);
                    }
                }
                if let Some([x, y]) = at {
                    (reply.changed, self.places.pointed) = self.covered(x, y)?;
                }
                reply.changed |= before != self.places.pointed;
                if self.places.pointed.is_none() {
                    reply.changed |= self
                        .tell(at.map_or(Input::PointerLeave, |[x, y]| Input::PointerMove { x, y }))?
                        .0;
                }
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
            Command::Engine(i) => i,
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
        let mut input = input;
        let clicked = match input {
            Input::Pointer {
                x,
                y,
                secondary: false,
            } => Some((x, y)),
            // A long one asks for a menu.
            Input::TouchEnd { x, y, ms } => {
                let start = self.navigation.touch_start;
                let short = start.is_some_and(|start| ms.saturating_sub(start) < 500);
                short.then_some((x, y))
            }
            _ => None,
        };
        if let Some((x, y)) = clicked {
            let (changed, covered) = self.covered(x, y)?;
            reply.changed |= changed;
            if let Some(node) = covered {
                if matches!(input, Input::TouchEnd { .. }) {
                    self.navigation.touch_start = None;
                    reply.changed |= self.tell(Input::TouchCancel)?.0;
                }
                if self.link_of(node).is_some() {
                    self.follow(node, &mut reply)?;
                    return Ok(reply);
                }
                let key = self.reach(node)?;
                reply.changed = true;
                let Some(key) = key else {
                    return Ok(reply);
                };
                input = Input::Key(key);
            }
        }
        let target = match input {
            Input::Pointer {
                x,
                y,
                secondary: false,
            } => {
                let (changed, node) = self.under(x, y, false)?;
                reply.changed |= changed;
                node
            }
            Input::Key(Key::Enter) => self.focus(),
            Input::TouchStart { ms, .. } => {
                self.navigation.touch_start = Some(ms);
                None
            }
            Input::TouchEnd { x, y, ms }
                if self
                    .navigation
                    .touch_start
                    .take()
                    .is_some_and(|start| ms.saturating_sub(start) < 500) =>
            {
                let (changed, node) = self.under(x, y, true)?;
                reply.changed |= changed;
                node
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
                reply.changed |= self.pan([self.origin[0] + dx, self.origin[1] + dy]);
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

    fn follow(&mut self, node: u32, reply: &mut Reply) -> Result<(), String> {
        let doc = self.session.document();
        let Some(node) = doc.node_id(node as usize) else {
            return Ok(());
        };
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
                if let Some(fragment) = href.strip_prefix('#') {
                    let name = fragment.to_owned();
                    self.fragment(&name, reply)?;
                } else if let Some(url) = sibling(doc.url(), href) {
                    let mut back = self.navigation.back.clone();
                    if back.len() == 32 {
                        back.remove(0);
                    }
                    back.push((doc.url().clone(), self.origin));
                    reply.local = Some(loading::Request::local(url, [0.; 2], back));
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

    pub(super) fn fragment(&mut self, fragment: &str, reply: &mut Reply) -> Result<(), String> {
        // A part that fades in starts to at the page's own time.
        self.catch_up()?;
        let engine = &mut self.fonts.engine;
        let tab = engine.navigate(&mut self.session, fragment);
        if engine.set_fragment(&mut self.session, fragment) || tab {
            self.sync_tables()?;
            reply.changed = true;
        }
        if fragment.is_empty() {
            reply.changed |= self.scroll(Motion::Top);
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
