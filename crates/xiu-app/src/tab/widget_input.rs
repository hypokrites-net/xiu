//! The native chrome receives input before the editor, a capture or a program.
use super::*;
use winit::event::{ElementState, MouseButton, TouchPhase};
use xiu_core::controls::{Stop, Symbol, Zone};
use xiu_core::menu::{self, Identity, Menu, MenuKey, MenuOutcome, Reserved, Spot};

/// How long the pointer rests on a row before its submenu opens, and on a row of a parent
/// before the submenus beside it close: one may cross other rows on the way into a submenu.
pub(super) const REST_MS: u64 = 300;
/// The cross of a panel, among the ids of its rows.
const CROSS: &str = "xiu.panel.cross";

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(super) enum Owner {
    Menu,
    Tab,
    Window,
}

/// What a frame shows of the window's own that the surfaces do not know.
#[derive(Default)]
pub(super) struct Look {
    /// Whether the text is.
    pub(super) shown: bool,
    /// Where the keys stand.
    pub(super) focus: controls::Focus,
    /// The title of what is in front.
    pub(super) title: String,
    /// How the text is brought up.
    pub(super) tip: Option<&'static str>,
}

impl Surfaces {
    /// What stands in front in the row. λ, which is no tab, is red only while the console's text is seen.
    pub(super) fn marked(&self, shown: bool) -> u64 {
        match self.active_id() {
            CONSOLE if !shown => ROOT,
            id => id,
        }
    }

    /// The row, the title and what the window says, with the text and without it.
    pub(super) fn draw_chrome(
        &self,
        renderer: &mut Renderer,
        pointer: &mut WidgetPointer,
        flash_at: Option<u64>,
        look: &Look,
        hover: Option<&str>,
        draw: impl FnOnce(&mut Renderer, xiu_render::Widgets<'_>) -> FrameOutcome,
    ) -> FrameOutcome {
        let menu = self.widget();
        let layout = menu.map(|m| renderer.menu_layout(m));
        let tab = self.tabs.as_ref().filter(|_| self.front == Front::Tab);
        let labels: Vec<_> = self.tabs.order.iter().map(|s| s.label()).collect();
        let blocks = self.row_blocks();
        let items: Vec<Vec<_>> = blocks
            .iter()
            .map(|block| block.items.iter().map(|item| item.drawn()).collect())
            .collect();
        let right: Vec<_> = blocks
            .iter()
            .zip(&items)
            .map(|(block, items)| xiu_render::RowBlock {
                ground: block.ground,
                items,
            })
            .collect();
        let cols = renderer.size().0 / renderer.cell().width.max(1);
        let focus = look.focus;
        let (prompt, bar, caret) = self.fields((cols as usize).saturating_sub(2), focus);
        let suggestions = self.address.as_ref().map(address::Address::suggestions);
        let hint = self.hint(pointer, focus);
        let widgets = xiu_render::Widgets {
            tabs: Some(xiu_render::TabBars {
                tabs: &labels,
                active: self.marked(look.shown),
                news: self.news,
                address: prompt.as_deref(),
                suggestions: suggestions.as_deref().unwrap_or_default(),
                chosen: self.address.as_ref().and_then(address::Address::chosen),
                message: self.message.as_deref().or(self.page_notice.as_deref()),
                sign: None,
                hint: hint.as_ref().map(|(stop, text)| (*stop, text.as_str())),
                focus: focus.current(),
                right: &right,
            }),
            menu: menu.zip(layout.as_ref()),
            find: bar.as_deref().filter(|_| look.shown),
            title: Some(&look.title),
            caret,
            status: self
                .page_notice
                .as_deref()
                .or_else(|| tab.and_then(Tab::status))
                .or(hover)
                .or(look.tip),
            frames: self.frames.as_ref().map(|frames| frames.text()),
            version: Some(xiu_command::VERSION),
            sign: self.sign.as_ref().map(|(sign, _)| sign.as_str()),
            flash: flash_at.is_some_and(|now| tab.is_some_and(|t| t.flashing(now))),
        };
        let outcome = draw(renderer, widgets);
        if outcome == FrameOutcome::Presented {
            pointer.presented(self, layout);
            pointer.bars = renderer.tab_hits().clone();
        }
        outcome
    }

    /// What a block of the row has no room for, while the keys stand on it or the pointer rests there.
    pub(super) fn hint(
        &self,
        pointer: &WidgetPointer,
        focus: controls::Focus,
    ) -> Option<(Stop, String)> {
        if self.owner().is_some() || self.address.is_some() {
            return None;
        }
        let stop = match focus.current() {
            Some(Stop::CloseTab(id)) => Stop::Tab(id),
            Some(stop @ (Stop::Tab(_) | Stop::NewTab)) => stop,
            _ => pointer.rested()?,
        };
        let text = match stop {
            Stop::Tab(CONSOLE) => {
                let state = self.tabs.console_info().state;
                let news = if self.news { "  ·  new output" } else { "" };
                format!("Console  ·  {state}{news}  ·  Ctrl+Alt+Home")
            }
            Stop::Tab(id) => self.tab_lines(id)?.join("  ·  "),
            Stop::Plugin(at) => self.plugin_hint(at)?,
            _ => "New tab  ·  Ctrl+Shift+T".into(),
        };
        Some((stop, text))
    }

    /// The address prompt and the search field as drawn, and the caret of the one that is edited:
    /// keys and composed text go to the prompt first, and to neither while the keys stand on a
    /// control or a tab.
    pub(super) fn fields(
        &self,
        columns: usize,
        focus: controls::Focus,
    ) -> (Option<String>, Option<String>, Option<xiu_render::Caret>) {
        let (bar, find) = self.find.as_ref().map(|f| f.line()).unzip();
        let (prompt, address) = self.address.as_ref().map(|a| a.line(columns)).unzip();
        let caret = address
            .map(xiu_render::Caret::Address)
            .or(find.map(xiu_render::Caret::Find))
            .filter(|_| focus.current().is_none());
        (prompt, bar, caret)
    }

    pub(super) fn owner(&self) -> Option<Owner> {
        let tab = self.tabs.as_ref();
        if tab.is_some_and(|t| t.widget.is_some() && t.close_target() == Some(CloseTarget::Window))
        {
            Some(Owner::Window)
        } else if self.menu.is_some() {
            Some(Owner::Menu)
        } else if self.front == Front::Tab && tab.is_some_and(|t| t.widget.is_some()) {
            Some(Owner::Tab)
        } else {
            None
        }
    }

    pub(super) fn widget(&self) -> Option<&Menu> {
        match self.owner()? {
            Owner::Menu => self.menu.as_ref(),
            Owner::Tab | Owner::Window => self.tabs.as_ref()?.widget.as_ref(),
        }
    }

    pub(super) fn widget_ticket(&self) -> Option<(Owner, u64)> {
        let owner = self.owner()?;
        Some((
            owner,
            match owner {
                Owner::Menu => 0,
                Owner::Window | Owner::Tab => self.tabs.as_ref()?.widget_generation,
            },
        ))
    }

    pub(super) fn widget_mut(&mut self) -> Option<&mut Menu> {
        match self.owner()? {
            Owner::Menu => self.menu.as_mut(),
            Owner::Tab | Owner::Window => self.tabs.as_mut()?.widget.as_mut(),
        }
    }

    pub(super) fn widget_route(&self, stroke: &Stroke, ctx: KeyContext) -> Option<TabKey> {
        let owner = self.owner()?;
        // Recognize the host chords even when the underlying grid is hidden or in a scan.
        let host = route_tab_key(
            stroke,
            KeyContext {
                shown: true,
                tab_front: true,
                page: false,
                exclusive: false,
                ..ctx
            },
            || false,
        );
        // Beside the question's own choices these reach the program, so not while its text is hidden.
        let trust = ctx.shown
            && owner == Owner::Tab
            && self
                .widget()
                .is_some_and(|w| w.identity == Identity::Reserved(Reserved::Trust));
        Some(match host {
            TabKey::Toggle
            | TabKey::Switch
            | TabKey::Select(_)
            | TabKey::Console
            | TabKey::Commands
            | TabKey::Close => host,
            TabKey::Paste if trust => TabKey::Paste,
            _ if trust
                && stroke.mods == ModifiersState::CONTROL
                && stroke.pressed
                && !stroke.repeat
                && (stroke.logical.eq_ignore_ascii_case("c")
                    || (!stroke.logical.is_ascii() && stroke.code == "KeyC")) =>
            {
                TabKey::InterruptPaste
            }
            _ => TabKey::Widget,
        })
    }

    pub(super) fn widget_key(
        &mut self,
        key: &Stroke,
        now: u64,
        layout: Option<&menu::Layout>,
    ) -> MenuOutcome {
        let Some(nav) = key.menu_key(now) else {
            return MenuOutcome::Stay;
        };
        self.widget_mut()
            .map_or(MenuOutcome::Stay, |w| menu::key_in(w, nav, layout))
    }
}

#[derive(Default)]
pub(super) struct WidgetPointer {
    pub(super) layout: Option<menu::Layout>,
    pub(super) point: Option<(f64, f64)>,
    /// Where the last presented frame has the row of tabs, or the line of an address in its place.
    pub(super) bars: xiu_render::TabHits,
    /// The profiles that its suggestions stand for, in their order.
    pub(super) offered: Vec<usize>,
    /// The block of the row that the pointer is on, when its hint is due, and whether that has been told.
    dwell: Option<(Stop, u64, bool)>,
    drawn: Option<(Owner, u64)>,
    /// The rows of each drawn pop-up, the topmost first.
    rows: Vec<Vec<&'static str>>,
    /// The finger, the question, the steps back to the pop-up and the row.
    press: Option<(Option<u64>, u64, usize, &'static str)>,
    /// The row the pointer rests on, as steps back and id, the row the keys were on then, and
    /// when the rest takes effect.
    rest: Option<(usize, &'static str, usize, u64)>,
    /// The part of a row the wheel has turned since the last whole one.
    wheel_part: f64,
}

/// The pop-up `back` steps below `menu`.
fn below(menu: &Menu, back: usize) -> Option<&Menu> {
    std::iter::successors(Some(menu), |m| m.parent()).nth(back)
}

impl WidgetPointer {
    /// The panel of the last frame is not the one to click on any more. The bars are.
    pub(super) fn forget(&mut self) {
        *self = Self {
            point: self.point,
            bars: std::mem::take(&mut self.bars),
            offered: std::mem::take(&mut self.offered),
            ..Self::default()
        };
    }

    /// Keyboard and pointer approvals both require an actual presented frame
    /// for this generation, with the whole operation and both choices visible.
    pub(super) fn shows_question(&self, surfaces: &Surfaces, expected: Reserved) -> bool {
        let (Some(menu), Some(layout)) = (surfaces.widget(), &self.layout) else {
            return false;
        };
        menu.identity == Identity::Reserved(expected)
            && self.drawn == surfaces.widget_ticket()
            && layout.title_text.concat() == menu.title_lines.concat()
            && layout.rows.len() == menu.items.len()
    }

    pub(super) fn presented(&mut self, surfaces: &Surfaces, layout: Option<menu::Layout>) {
        self.layout = layout;
        let address = surfaces.address.as_ref();
        self.offered = address.map(|a| a.offered()).unwrap_or_default();
        self.drawn = surfaces.widget_ticket();
        self.rows = std::iter::successors(surfaces.widget(), |m| m.parent())
            .map(|m| m.items.iter().map(|i| i.id).collect())
            .collect();
    }

    /// The row or the cross under `point`, as steps back, row and id: only of pop-ups that
    /// are still what the last frame showed.
    fn aim(
        &self,
        surfaces: &Surfaces,
        point: Option<(f64, f64)>,
    ) -> Option<(usize, usize, &'static str)> {
        let menu = surfaces.widget()?;
        if self.drawn != surfaces.widget_ticket() || self.rows.len() != menu.depth() + 1 {
            return None;
        }
        match menu::spot(self.layout.as_ref()?, point?)? {
            Spot::Cross => Some((0, usize::MAX, CROSS)),
            Spot::Panel(_) => None,
            Spot::Row(back, row) => {
                let item = below(menu, back)?.items.get(row)?;
                (self.rows.get(back)?.get(row) == Some(&item.id)).then_some((back, row, item.id))
            }
        }
    }

    /// The pointer moved over a menu. A row of the topmost pop-up has the focus at once. A
    /// row that opens a submenu, or a row of a parent, counts once the pointer rested on it.
    ///
    /// Only where a list of commands is the topmost pop-up. A question is answered by a press or
    /// by the keys, never by a pointer that passes over it, and under Help the menu waits.
    pub(super) fn hover(&mut self, surfaces: &mut Surfaces, now: u64) -> bool {
        let plain = surfaces
            .widget()
            .is_some_and(|m| m.identity == Identity::Menu);
        let aim = self
            .aim(surfaces, self.point)
            .filter(|_| plain && surfaces.owner() == Some(Owner::Menu) && self.press.is_none());
        let Some((back, row, id)) = aim.filter(|aim| aim.2 != CROSS) else {
            self.rest = None;
            return false;
        };
        // Rows that do not all fit move under the focus: there the focus stays with the keys
        // and the wheel, or the rows would run from under the pointer.
        let all_drawn = self.layout.as_ref().is_some_and(|l| l.first_item == 0)
            && self.rows.first().map(Vec::len) == self.layout.as_ref().map(|l| l.rows.len());
        let Some(menu) = surfaces.widget_mut() else {
            return false;
        };
        let Some(item) = below(menu, back).and_then(|m| m.items.get(row)) else {
            return false;
        };
        let leads = below(menu, back).is_some_and(|m| m.focus == row);
        let waits = item.enabled.is_ok()
            && if back == 0 {
                !item.children.is_empty()
            } else {
                !leads
            };
        let moves = back == 0 && item.enabled.is_ok() && !leads && all_drawn;
        if moves {
            menu.focus = row;
        }
        if !waits {
            self.rest = None;
        } else if !matches!(self.rest, Some((b, i, f, _)) if (b, i, f) == (back, id, menu.focus)) {
            self.rest = Some((back, id, menu.focus, now + REST_MS));
        }
        moves
    }

    /// The pointer is on this block of the row now, or on none. Whether a hint goes with that.
    pub(super) fn over_block(&mut self, stop: Option<Stop>, now: u64) -> bool {
        if self.dwell.map(|(on, _, _)| on) == stop {
            return false;
        }
        let shown = self.rested().is_some();
        self.dwell = stop.map(|stop| (stop, now + REST_MS, false));
        shown
    }

    /// The block whose hint is shown because the pointer rests on it.
    fn rested(&self) -> Option<Stop> {
        self.dwell
            .filter(|(_, _, told)| *told)
            .map(|(stop, _, _)| stop)
    }

    pub(super) fn rest_deadline(&self) -> Option<u64> {
        let hint = self.dwell.filter(|(_, _, told)| !told);
        let row = self.rest.map(|(_, _, _, due)| due);
        row.into_iter().chain(hint.map(|(_, due, _)| due)).min()
    }

    /// The pointer has rested: the hint of a block, or back to the pop-up it is on, to that row, and into its
    /// submenu.
    pub(super) fn tick(&mut self, surfaces: &mut Surfaces, now: u64) -> bool {
        let mut hint = false;
        if let Some((_, due, told)) = &mut self.dwell
            && !*told
            && now >= *due
        {
            (*told, hint) = (true, true);
        }
        self.rest_in_menu(surfaces, now) || hint
    }

    fn rest_in_menu(&mut self, surfaces: &mut Surfaces, now: u64) -> bool {
        let Some((back, id, focus, _)) = self.rest.filter(|(_, _, _, due)| now >= *due) else {
            return false;
        };
        self.rest = None;
        if self.aim(surfaces, self.point).map(|(b, _, i)| (b, i)) != Some((back, id)) {
            return false;
        }
        // A key that moved since then has the last word.
        let Some(menu) = surfaces.widget_mut().filter(|m| m.focus == focus) else {
            return false;
        };
        let Some(row) = below(menu, back).and_then(|m| m.items.iter().position(|i| i.id == id))
        else {
            return false;
        };
        menu.back(back);
        menu.focus = row;
        if !menu.items[row].children.is_empty() {
            menu::activate(menu, row);
        }
        self.layout = None;
        true
    }

    /// The wheel over an open menu, `rows` down, parts of a row kept for the next turn: only the
    /// topmost pop-up moves, and only with the pointer on it. Nothing below it takes the wheel,
    /// and a question none at all: its answer is not moved by a wheel.
    pub(super) fn wheel(&mut self, surfaces: &mut Surfaces, rows: f64) -> bool {
        let on_top = self.point.zip(self.layout.as_ref()).is_some_and(|(p, l)| {
            matches!(
                menu::spot(l, p),
                Some(Spot::Row(0, _) | Spot::Panel(0) | Spot::Cross)
            )
        });
        let Some(menu) = surfaces
            .widget_mut()
            .filter(|m| on_top && (m.identity == Identity::Menu || m.scrolls()))
        else {
            self.wheel_part = 0.;
            return false;
        };
        let total = self.wheel_part + rows;
        let whole = total.trunc();
        self.wheel_part = total - whole;
        if whole == 0. {
            return false;
        }
        let rows = whole as isize;
        menu.scroll(if menu.scrolls() { 3 * rows } else { rows });
        true
    }

    /// Use the layout of the last presented frame. A drag across rows never
    /// accepts either answer; a release after a model change must match its ID.
    pub(super) fn event(
        &mut self,
        surfaces: &mut Surfaces,
        controls: &Layout,
        event: &WindowEvent,
    ) -> Option<MenuOutcome> {
        let (begin, end, finger, point) = match event {
            WindowEvent::CursorMoved { position, .. } => {
                self.point = Some((position.x, position.y));
                return None;
            }
            WindowEvent::CursorLeft { .. } => {
                self.point = None;
                self.press = None;
                return None;
            }
            WindowEvent::Touch(touch) if touch.phase == TouchPhase::Cancelled => {
                self.press = None;
                return surfaces.owner().map(|_| MenuOutcome::Stay);
            }
            WindowEvent::MouseInput {
                button: MouseButton::Left,
                state,
                ..
            } => (
                *state == ElementState::Pressed,
                *state == ElementState::Released,
                None,
                self.point,
            ),
            WindowEvent::Touch(touch) => (
                touch.phase == TouchPhase::Started,
                touch.phase == TouchPhase::Ended,
                Some(touch.id),
                Some((touch.location.x, touch.location.y)),
            ),
            _ => return None,
        };
        let (owner, generation) = surfaces.widget_ticket()?;
        // Any pop-up of the chain takes the press, the topmost under the point first.
        let over = point.and_then(|p| menu::spot(self.layout.as_ref()?, p));
        let aim = self.aim(surfaces, point);
        let menu = surfaces.widget_mut()?;
        if begin {
            self.press = aim.map(|(back, _, id)| (finger, generation, back, id));
            self.rest = None;
        }
        if over.is_none()
            && point.is_some_and(|(x, y)| {
                matches!(
                    controls.zone(x, y),
                    Zone::Symbol(Symbol::Cross | Symbol::Circle)
                )
            })
        {
            return None;
        }
        if end {
            let pressed = self.press.take();
            if let Some((back, row, id)) = aim
                && pressed == Some((finger, generation, back, id))
            {
                if id == CROSS {
                    return Some(menu::key_in(menu, MenuKey::Escape, self.layout.as_ref()));
                }
                // A row of a parent: back to that parent first, then what the row says.
                menu.back(back);
                return Some(menu::activate(menu, row));
            }
            if owner == Owner::Menu
                && over.is_none()
                && pressed.is_none()
                && point.is_some()
                && self.layout.is_some()
            {
                return Some(MenuOutcome::Back);
            }
        }
        Some(MenuOutcome::Stay)
    }
}
