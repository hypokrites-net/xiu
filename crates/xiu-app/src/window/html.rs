//! Dispatch only to the local document below the symbols while the
//! terminal overlay is hidden. Keep a press tied to its original surface.
mod bar;
mod lifecycle;
mod paged;
mod picker;
mod site;
#[cfg(test)]
mod tests;
mod text;
use super::*;
use crate::page::{
    Bar, Shared,
    input::{Command, NOTCH, Reply},
};
use crate::tab::scroll::Motion;
use lhtml_engine::elements::{Input, Key};
pub(super) use lifecycle::is_page;
pub(super) use picker::{Colours, colours};
use text::Drag;
use winit::event::{MouseButton, MouseScrollDelta, TouchPhase};
use xiu_core::menu::{Identity, MenuItem, Scope};

#[derive(Default)]
pub(super) struct Html {
    pub source: Option<Shared>,
    startup: Option<std::path::PathBuf>,
    loader: crate::page::loading::Loader,
    pending: Option<Box<crate::page::loading::Pending>>,
    question: Option<Box<lifecycle::Question>>,
    generation: u64,
    active: bool,
    mouse: Option<(MouseButton, Press)>,
    touch: Option<(u64, Press)>,
    /// How far below the upper end of its thumb the mouse holds the scroll bar.
    bar: Option<f32>,
    link: Option<String>,
    /// The tab whose page `source` is. Without one it is the window's.
    of: Option<u64>,
    /// The pages of the other tabs, and the window's behind them.
    tabs: HashMap<u64, paged::Kept>,
    window: Option<paged::Kept>,
    /// What the page of a new tab holds while it is in front.
    picker: Option<picker::Picker>,
    /// What was chosen there.
    chosen: Option<picker::Chosen>,
    finder: picker::Finder,
    /// The tab that is there only for the page that the open question is about.
    asks_aside: Option<u64>,
    /// The place that the open menu is about, by its name.
    menu_of: Option<String>,
    writer: crate::page::own::Writer,
    /// The page of a new tab that has become a session.
    spare: Option<Shared>,
    /// The new tab whose page stopped. It is written again when the tab comes back to the front.
    broken: Option<u64>,
    /// Whether the renderer has `source`.
    drawn: bool,
    /// The renderer still has the page that was left, for the text that comes on over it.
    under: bool,
    /// Where the page that is loading goes, its file, and what to remember on success.
    place: paged::Place,
    path: String,
    by_hand: Option<xiu_core::recent::Recent>,
    pub folders: files::Folders,
}

#[cfg(test)]
impl Html {
    /// With the fonts of the tests.
    pub(super) fn fix_for_tests(&mut self) {
        self.loader = crate::page::loading::Loader::fixed();
        self.writer = crate::page::own::Writer::fixed();
    }
}

struct Press {
    start: [f32; 2],
    tab: u64,
    generation: u64,
    node: Option<u32>,
    cancelled: bool,
    drag: Drag,
    actionable: bool,
}

impl<P: Clone + Send + Sync + 'static> Xiu<P> {
    pub(super) fn html_visible(&self) -> bool {
        self.html.source.is_some() && !self.shown() && !self.keyboard.page.active()
    }

    pub(super) fn html_ready(&self) -> bool {
        // The line of an address has the keys and the clicks while it is open.
        self.html_visible()
            && self.focused
            && self.surfaces.owner().is_none()
            && self.surfaces.address.is_none()
    }

    pub(super) fn html_redraw(&mut self) {
        self.misses.rearm();
        if let Some(window) = &self.window {
            window.request_redraw();
        }
    }

    pub(super) fn sync_html(&mut self) {
        if self.html.question.is_some() && !self.file_question() {
            self.html.forget_question();
        }
        self.place_tab_page();
        self.sync_picker();
        self.sync_folders();
        if self.html.source.is_some() && !self.html.drawn && self.renderer.is_some() {
            self.show_source();
        }
        let Some(source) = &self.html.source else {
            return;
        };
        if source.lock().map_or(true, |p| p.failed()) {
            self.stopped_html();
            return;
        }
        let active = self.html_ready() && self.pointer.focus.current().is_none();
        if self.html.active && !active {
            self.cancel_html_press();
            for owner in self.chrome_keys.values_mut() {
                if *owner == RepeatIn::Html {
                    *owner = RepeatIn::Never;
                }
            }
            self.html_send(Command::Engine(Input::Blur));
        }
        self.html.active = active;
    }

    /// Whether the mouse or a finger is down on something of the page.
    pub(super) fn html_held(&self) -> bool {
        let mouse = self.html.mouse.as_ref().map(|(_, press)| press);
        let touch = self.html.touch.as_ref().map(|(_, press)| press);
        mouse.into_iter().chain(touch).any(|press| !press.cancelled)
    }

    pub(super) fn cancel_html_press(&mut self) {
        self.let_go_of_bar();
        if let Some((_, p)) = &mut self.html.mouse {
            p.cancelled = true;
            p.drag = Drag::Never;
        }
        if let Some((_, p)) = &mut self.html.touch {
            p.cancelled = true;
        }
    }

    pub(super) fn html_send(&mut self, command: Command) -> bool {
        if self.keep_secret(&command) {
            return true;
        }
        let Some(source) = &self.html.source else {
            return false;
        };
        let now = self.started.elapsed().as_millis() as u64;
        let (
            Reply {
                changed,
                local,
                web,
                notice,
                press,
            },
            failed,
        ) = match source.lock() {
            Ok(mut p) => {
                p.set_time(now);
                (p.send(command), p.failed())
            }
            Err(_) => (Reply::default(), true),
        };
        if failed {
            self.stopped_html();
            return true;
        }
        if let Some(request) = local {
            self.load_html(request);
            return true;
        }
        if let Some(press) = press {
            if !self.press_site(&press) && !self.press_folders(&press) {
                self.press_picker(&press);
            }
            return true;
        }
        let web = web.and_then(|s| match xiu_term::links::judge(&s, false, "") {
            xiu_term::links::LinkAction::Open(uri) => Some(uri),
            _ => None,
        });
        let prompt = web.is_some() || notice.is_some();
        if prompt {
            let mut items = vec![MenuItem::new(
                "html.cancel",
                "Close",
                Scope::Window,
                menu::Action::Cancel,
            )];
            self.html.link = None;
            let title = if let Some(uri) = web {
                items.push(MenuItem::new(
                    "html.open",
                    "Open link",
                    Scope::Window,
                    menu::Action::OpenLink,
                ));
                let asks = notice.unwrap_or("Open in the browser?");
                let title = vec![asks.into(), viewer::hover(&uri)];
                self.html.link = Some(uri);
                title
            } else {
                vec![notice.unwrap_or_default().into()]
            };
            self.surfaces.menu = Some(Menu::new(Identity::Menu, title, items, 0));
            self.widget_pointer.layout = None;
            self.cancel_html_press();
        }
        if changed || prompt {
            self.update_pointer_icon();
            self.html_redraw();
        }
        changed || prompt
    }

    fn html_prompt(&self) -> bool {
        self.surfaces
            .menu
            .as_ref()
            .and_then(|m| m.items.first())
            .is_some_and(|i| i.id == "html.cancel")
    }

    pub(super) fn html_answer(&mut self, outcome: MenuOutcome) -> bool {
        if self.page_answer(outcome) || self.place_answer(outcome) {
            return true;
        }
        if self.surfaces.owner() != Some(Owner::Menu) || !self.html_prompt() {
            return false;
        }
        if outcome != MenuOutcome::Stay {
            let link = self.html.link.take();
            self.surfaces.menu = None;
            self.widget_pointer.layout = None;
            if self.html_ready()
                && outcome == MenuOutcome::Activate(menu::Action::OpenLink)
                && let Some(uri) = link
            {
                let _ = self.show_action(xiu_term::ViewerAction::Open(uri));
            }
        }
        true
    }

    pub(super) fn html_route(&mut self, stroke: &Stroke, ctx: KeyContext) -> Option<TabKey> {
        if self.page_shortcut(stroke, ctx) {
            return Some(TabKey::Consumed);
        }
        if !self.html_ready() || self.pointer.focus.current().is_some() {
            return None;
        }
        // Text that is chosen on the page of a folder is copied as text.
        let ctrl = stroke.mods.control_key() && !stroke.mods.alt_key();
        let of_folder = ["a", "c", "v"].contains(&stroke.logical.to_lowercase().as_str());
        if ctrl
            && of_folder
            && stroke.pressed
            && self.folder_tab().is_some()
            && self.html_text().is_none()
            && self.folder_key(stroke)
        {
            return Some(TabKey::Consumed);
        }
        if self.html_clipboard(stroke) {
            return Some(TabKey::Consumed);
        }
        let route = route_tab_key(
            stroke,
            KeyContext {
                shown: true,
                tab_front: true,
                ..ctx
            },
            || false,
        );
        match route {
            TabKey::Switch
            | TabKey::Select(_)
            | TabKey::Console
            | TabKey::Commands
            | TabKey::NewTab
            | TabKey::Close => {
                // What it chooses in the row shows the text.
                self.cancel_html_press();
                self.chrome_keys
                    .insert(stroke.code.clone(), RepeatIn::Never);
                Some(route)
            }
            TabKey::Toggle
            | TabKey::ResetScene
            | TabKey::Font(_)
            | TabKey::Opacity { .. }
            | TabKey::Control(_) => Some(route),
            _ => {
                self.html_key(stroke);
                Some(TabKey::Consumed)
            }
        }
    }

    pub(super) fn html_key(&mut self, stroke: &Stroke) -> bool {
        if !self.html_ready() || self.pointer.focus.current().is_some() || !stroke.pressed {
            return false;
        }
        if (self.composing && self.html_composes()) || stroke.logical == "Process" {
            return true;
        }
        if self.picker_key(stroke) || self.folder_key(stroke) {
            return true;
        }
        let shift = stroke.mods.shift_key();
        let typing = self
            .html
            .source
            .as_ref()
            .and_then(|s| s.lock().ok())
            .is_some_and(|p| p.typing());
        // AltGr is Ctrl and Alt on some layouts.
        let typed = stroke
            .text
            .as_ref()
            .filter(|_| {
                typing && (stroke.altgr || (stroke.mods - ModifiersState::SHIFT).is_empty())
            })
            .filter(|t| !t.is_empty() && !t.chars().any(char::is_control));
        let command = if let Some(text) = typed {
            Command::Engine(Input::Text(text.clone()))
        } else if stroke.mods == ModifiersState::ALT && stroke.logical == "ArrowLeft" {
            Command::Back
        } else if stroke.mods == ModifiersState::ALT && stroke.logical == "ArrowRight" {
            Command::Forward
        } else if !(stroke.mods - ModifiersState::SHIFT).is_empty() {
            return false;
        } else {
            match stroke.logical.as_str() {
                " " | "Space" if shift => Command::Scroll(Motion::PageUp),
                k => Command::Engine(Input::Key(match k {
                    "Tab" if shift => Key::BackTab,
                    "Tab" => Key::Tab,
                    "Enter" => Key::Enter,
                    " " | "Space" => Key::Space,
                    "Home" => Key::Home,
                    "End" => Key::End,
                    "ArrowUp" => Key::Up,
                    "ArrowDown" => Key::Down,
                    "ArrowLeft" => Key::Left,
                    "ArrowRight" => Key::Right,
                    "PageUp" => Key::PageUp,
                    "PageDown" => Key::PageDown,
                    "Backspace" if typing => Key::Backspace,
                    "Delete" if typing => Key::Delete,
                    "Escape" => Key::Escape,
                    "ContextMenu" => Key::ContextMenu,
                    "F10" if shift => Key::ContextMenu,
                    _ => return false,
                })),
            }
        };
        self.html_key_is_down(stroke);
        self.html_send(command);
        true
    }

    /// While it is held it goes on only here.
    pub(super) fn html_key_is_down(&mut self, stroke: &Stroke) {
        if !stroke.repeat {
            self.chrome_keys.insert(stroke.code.clone(), RepeatIn::Html);
        }
    }

    pub(super) fn html_hover(&self) -> bool {
        let point = self.widget_pointer.point.filter(|&at| !self.on_bar(at));
        let Some(at) = point.and_then(|at| self.html_at(at)) else {
            return false;
        };
        let page = self.html.source.as_ref().and_then(|s| s.lock().ok());
        at.actionable || page.is_some_and(|p| p.over_link())
    }

    fn html_at(&self, at: (f64, f64)) -> Option<Press> {
        let layout = self.pointer.layout();
        if !self.html_ready() || layout.zone(at.0, at.1) != controls::Zone::Content {
            return None;
        }
        let p = self.html.source.as_ref()?.lock().ok()?;
        let v = p.viewport();
        // The row of tabs is not over the page but beside it.
        let [x, y] = p.point(at, self.page_room().0);
        let [left, top] = p.origin()?;
        if !(left..left + v.width).contains(&x) || !(top..top + v.height).contains(&y) {
            return None;
        }
        let node = p.hit([x, y]);
        let actionable = node
            .and_then(|id| p.regions().iter().find(|r| r.node == id))
            .and_then(|r| p.action_role(r))
            .is_some();
        Some(Press {
            start: [x, y],
            tab: self.surfaces.active_id(),
            generation: p.generation(),
            node,
            actionable,
            cancelled: false,
            drag: Drag::Ready,
        })
    }

    pub(super) fn html_wheel(&mut self, delta: MouseScrollDelta) -> bool {
        let Some(at) = self.widget_pointer.point.and_then(|p| self.html_at(p)) else {
            return false;
        };
        let (dx, dy) = match delta {
            MouseScrollDelta::LineDelta(x, y) => (-x * NOTCH, -y * NOTCH),
            MouseScrollDelta::PixelDelta(p) => {
                let scale = self.pointer.layout().scale;
                ((-p.x / scale) as f32, (-p.y / scale) as f32)
            }
        };
        if dx != 0. || dy != 0. {
            let selects = self.html_selects();
            if !selects {
                self.cancel_html_press();
            }
            let [x, y] = at.start;
            let input = Input::Wheel { x, y, dx, dy };
            // A touchpad says itself how it goes on, in parts of a notch. A selection goes with the page.
            let whole = |v: f32| v.fract() == 0.;
            let notch = matches!(delta, MouseScrollDelta::LineDelta(x, y) if whole(x) && whole(y));
            self.html_send(match notch && !selects {
                true => Command::Notch(input),
                false => Command::Engine(input),
            });
            if selects && let Some(point) = self.widget_pointer.point {
                self.html_drag(point);
            }
        }
        true
    }

    /// Scrolls what is at this point of the page.
    pub(super) fn html_wheel_at(&mut self, [x, y]: [f32; 2], [dx, dy]: [f32; 2]) {
        self.html_send(Command::Engine(Input::Wheel { x, y, dx, dy }));
    }

    pub(super) fn html_pointer(&mut self, event: &WindowEvent, ms: u64) -> bool {
        if self.html.source.is_none() {
            // Nobody has hold of the bar of a page that is gone.
            self.html.bar = None;
            return false;
        }
        if self.bar_pointer(event) {
            self.update_pointer_icon();
            return true;
        }
        let pressed = match event {
            WindowEvent::MouseInput { state, .. } => state.is_pressed(),
            WindowEvent::Touch(touch) => touch.phase == TouchPhase::Started,
            _ => false,
        };
        if pressed && let Some(mut page) = self.html.source.as_ref().and_then(|s| s.lock().ok()) {
            // What is pressed is what is seen, so it may not go on moving away.
            page.halt();
        }
        if self.folder_pointer(event, ms) {
            self.update_pointer_icon();
            return true;
        }
        match event {
            WindowEvent::CursorLeft { .. } => {
                if let Some((_, p)) = &mut self.html.mouse {
                    p.cancelled = true;
                }
                self.html_send(Command::Hover(None));
                return false;
            }
            WindowEvent::CursorMoved { position, .. } => {
                let at = (position.x, position.y);
                let at = self.html_at(at).filter(|_| !self.on_bar(at));
                if self.html.mouse.is_none() {
                    self.html_send(Command::Hover(at.map(|at| at.start)));
                    return false;
                }
                if let Some((_, p)) = &mut self.html.mouse
                    && !p.matches(at.as_ref())
                {
                    p.cancelled = true;
                }
                self.html_drag((position.x, position.y));
                return false;
            }
            WindowEvent::MouseInput { button, state, .. } => {
                let at = self.widget_pointer.point.and_then(|p| self.html_at(p));
                if state.is_pressed() {
                    let Some(at) = at else { return false };
                    self.cancel_composition();
                    if self.html.mouse.is_none()
                        && matches!(button, MouseButton::Left | MouseButton::Right)
                    {
                        self.html.mouse = Some((*button, at));
                    }
                } else {
                    if !self.html.mouse.as_ref().is_some_and(|(b, _)| b == button) {
                        return false;
                    }
                    let (_, press) = self.html.mouse.take().unwrap();
                    if press.drag == Drag::Selecting {
                        self.publish_html_selection();
                    }
                    if let Some(at) = at
                        && press.matches(Some(&at))
                        && !(*button == MouseButton::Right && self.menu_under_pointer())
                    {
                        let [x, y] = at.start;
                        self.html_send(Command::Engine(Input::Pointer {
                            x,
                            y,
                            secondary: *button == MouseButton::Right,
                        }));
                        self.folder_clicked();
                    }
                }
            }
            WindowEvent::Touch(t) => {
                let at = self.html_at((t.location.x, t.location.y));
                if t.phase == TouchPhase::Started {
                    let Some(at) = at else { return false };
                    if self.html.touch.is_some() {
                        return true;
                    }
                    let [x, y] = at.start;
                    self.html.touch = Some((t.id, at));
                    self.html_send(Command::Engine(Input::TouchStart { x, y, ms }));
                } else {
                    let Some((id, p)) = &mut self.html.touch else {
                        return false;
                    };
                    if *id != t.id {
                        return false;
                    }
                    let valid = p.matches(at.as_ref());
                    let input = match (t.phase, at) {
                        (TouchPhase::Moved, Some(at)) if valid => Input::TouchMove {
                            x: at.start[0],
                            y: at.start[1],
                        },
                        (TouchPhase::Ended, Some(at)) if valid => Input::TouchEnd {
                            x: at.start[0],
                            y: at.start[1],
                            ms,
                        },
                        _ => {
                            p.cancelled = true;
                            Input::TouchCancel
                        }
                    };
                    if t.phase != TouchPhase::Moved {
                        self.html.touch = None;
                    }
                    self.html_send(Command::Engine(input));
                }
            }
            _ => return false,
        }
        true
    }
}
impl Press {
    fn matches(&self, at: Option<&Self>) -> bool {
        !self.cancelled
            && at.is_some_and(|q| {
                q.tab == self.tab
                    && q.generation == self.generation
                    && q.node == self.node
                    && (q.start[0] - self.start[0]).hypot(q.start[1] - self.start[1]) <= 8.
            })
    }
}
