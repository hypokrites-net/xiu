//! The native window routes chrome first. A single presented inverse then
//! serves selection, hover, program reports and console gestures.
use super::*;
use winit::event::{ElementState, MouseScrollDelta};
use winit::window::CursorIcon;
use xiu_core::controls::Zone;
use xiu_core::scene::{Camera, Chord, Grid, Input, Point, Pose};
use xiu_term::MouseMode;
use xiu_term::input::{InputModes, Mods, MouseAction, MouseButton as Button, MouseInput};
use xiu_term::select::{Point as Endpoint, SelKind};

const WHEEL_IDLE_MS: u64 = 120;
const DRAG_SCROLL_MS: u64 = 40;
const DRAG_SCROLL_MAX_ROWS: usize = 12;
// Legacy reports add 32 to a one-based coordinate in a single byte.
const LEGACY_MOUSE_MAX_CELL: usize = u8::MAX as usize - 33;

#[derive(Clone, Copy, PartialEq)]
enum Drag {
    Turn,
    Program,
    Select(SelectionDrag),
}

#[derive(Clone, Copy, PartialEq)]
struct SelectionDrag {
    view: PresentedTab,
    anchor: Endpoint,
    clear_on_click: bool,
    scroll: Option<DragScroll>,
    scrolled: bool,
}

#[derive(Clone, Copy, PartialEq)]
struct DragScroll {
    cell: (usize, usize),
    up: bool,
    rows: u64,
    due: u64,
}

impl SelectionDrag {
    fn valid(self, s: &crate::tab::TabState) -> bool {
        self.view.matches(s)
            && s.term.selection().is_some()
            && self.anchor.line >= s.term.first_line()
            && self.anchor.line <= s.term.last_line()
    }
}

/// The history is painted one absolute row per piece. Freeze the origin under the same lock as the
/// prepared cells, before output can scroll the grid.
#[derive(Clone, Copy, PartialEq)]
pub(super) struct PresentedTab {
    id: u64,
    top: u64,
    epoch: u64,
    generation: u32,
    alt: bool,
}

impl PresentedTab {
    pub(super) fn new(id: u64, term: &xiu_term::Term, extras: &TermExtras<'_>) -> Self {
        Self {
            id,
            top: extras.first_line(term),
            epoch: extras.history_epoch,
            generation: term.generation(),
            alt: term.alt_screen(),
        }
    }

    fn endpoint(self, s: &crate::tab::TabState, (row, col): (usize, usize)) -> Option<Endpoint> {
        self.selection_endpoint(s, (row, col), SelKind::Chars)
    }

    fn matches(self, s: &crate::tab::TabState) -> bool {
        self.epoch == s.history_epoch && self.alt == s.term.alt_screen()
    }

    fn selection_endpoint(
        self,
        s: &crate::tab::TabState,
        (row, col): (usize, usize),
        kind: SelKind,
    ) -> Option<Endpoint> {
        if !self.matches(s) {
            return None;
        }
        s.term
            .view_selection_point(self.top.checked_add(row as u64)?, col, kind)
    }

    /// The cell the input method's candidates open beside: the cursor, or the caret inside the
    /// text being composed there.
    pub(super) fn cursor(
        self,
        term: &xiu_term::Term,
        extras: &TermExtras<'_>,
    ) -> Option<xiu_core::shell::Cursor> {
        let cursor = term.cursor();
        let row = usize::try_from(term.line_of(cursor.row, 0).checked_sub(self.top)?).ok()?;
        if row >= term.rows() {
            return None;
        }
        let (col, width) = extras.caret(term);
        Some(xiu_core::shell::Cursor { row, col, width })
    }
}

#[derive(Clone, Copy)]
struct Click {
    when: u64,
    at: Point,
    endpoint: Endpoint,
    kind: SelKind,
}

#[derive(PartialEq)]
struct LinkPress {
    at: Point,
    endpoint: Endpoint,
    target: viewer::Target,
    id: Option<std::sync::Arc<str>>,
}

#[derive(Default)]
pub(super) struct SceneMotion {
    drag: Option<Drag>,
    click: Option<Click>,
    link: Option<LinkPress>,
    pub(super) hover: Option<String>,
    // At most the three distinct buttons supported by the encoders.
    buttons: Vec<Button>,
    tracking: Option<(MouseMode, bool, bool)>,
    last_motion: Option<MouseInput>,
    capture_point: Option<Point>,
    program_at: Option<(usize, usize)>,
    cursor: Option<CursorIcon>,
    pub(super) wheel_idle: Option<u64>,
    /// Stays pending across synchronized-output holds and missed frames.
    pub(super) refresh: bool,
}

impl SceneMotion {
    pub(super) fn scroll_deadline(&self) -> Option<u64> {
        match self.drag {
            Some(Drag::Select(drag)) => drag.scroll.map(|edge| edge.due),
            _ => None,
        }
    }

    pub(super) fn tick(&mut self, now: u64) -> bool {
        if self.wheel_idle.is_some_and(|at| now >= at) {
            self.wheel_idle = None;
            if self.drag != Some(Drag::Turn) {
                self.refresh = true;
                return true;
            }
        }
        false
    }
}

type Presented = Option<(Camera, Grid)>;

/// Where composed text goes on the window, in whole physical pixels: at an open field's caret,
/// else in the cursor's cell.
pub(super) fn ime_area(
    field: Option<xiu_core::menu::Rect>,
    presented: Presented,
    cursor: Option<xiu_core::shell::Cursor>,
) -> Option<(PhysicalPosition<f64>, PhysicalSize<f64>)> {
    if let Some(r) = field {
        return Some((
            PhysicalPosition::new(f64::from(r.x), f64::from(r.y)),
            PhysicalSize::new(f64::from(r.width), f64::from(r.height)),
        ));
    }
    let ((camera, grid), cursor) = presented.zip(cursor)?;
    let cell = grid.cell;
    let origin = cell_origin(cursor.row, cursor.col, cell, grid.margins);
    let size = (cell.width * cursor.width as u32, cell.height);
    let ((x, y), (right, bottom)) = camera.project_area(origin, size)?;
    let (x, y) = (x.floor(), y.floor());
    Some((
        PhysicalPosition::new(x, y),
        PhysicalSize::new(right.ceil() - x, bottom.ceil() - y),
    ))
}

impl<P: Clone + Send + Sync + 'static> Xiu<P> {
    /// KeyboardPage stays under its fixed window hit targets during a turn.
    pub(super) fn scene_pose(&self) -> Pose {
        if self.keyboard.page.active() {
            Pose::FLAT
        } else {
            self.scene.pose()
        }
    }

    pub(super) fn scene_frame_done(
        &mut self,
        outcome: FrameOutcome,
        prepared: Option<PresentedTab>,
    ) {
        // Even a missed page frame can have prepared a native-size raster.
        if self.keyboard.page.active() {
            self.keyboard.page.frame_done(outcome);
            self.motion.refresh = true;
        } else if outcome == FrameOutcome::Presented {
            self.motion.refresh = false;
        }
        if outcome == FrameOutcome::Presented {
            self.presented_tab =
                prepared.filter(|_| self.tab_visible() && !self.keyboard.page.active());
            self.update_pointer_icon();
        }
    }

    pub(super) fn redraw_scene(&mut self) {
        self.misses.rearm();
        if let Some(window) = &self.window {
            window.request_redraw();
        }
    }

    pub(super) fn reset_scene(&mut self, scene: Scene) {
        self.scene = scene;
        // A reporting program still owns the release of its own press.
        if self.motion.drag == Some(Drag::Turn) {
            self.motion.drag = None;
            self.motion.link = None;
        }
        self.motion.wheel_idle = None;
        self.motion.refresh = true;
        self.redraw_scene();
    }

    pub(super) fn reset_scene_key(&mut self) {
        self.scene.input(Input::Digit0, Chord::CtrlShift, false);
        self.reset_scene(self.scene);
    }

    pub(super) fn captures_pointer(&self) -> bool {
        matches!(self.motion.drag, Some(Drag::Select(_) | Drag::Program))
    }

    /// Whether a button is held for the terminal: a selection, a program, or the view that is turned.
    pub(super) fn dragging(&self) -> bool {
        self.motion.drag.is_some()
    }

    pub(super) fn cancel_pointer(&mut self) {
        self.scene.input(Input::Cancel, Chord::Other, false);
        if let Some((row, col)) = self.motion.program_at {
            let modes = self.mouse_modes();
            let held = std::mem::take(&mut self.motion.buttons);
            let held: Vec<_> = held.into_iter().map(|b| (b, self.told_mods(b))).collect();
            if self.motion.tracking == Some((modes.mouse, modes.sgr_mouse, modes.pixel_mouse))
                && let Some(tab) = self.surfaces.tabs.as_mut()
            {
                let now = self.started.elapsed().as_millis() as u64;
                for (button, mods) in held {
                    tab.mouse(
                        now,
                        MouseInput {
                            button,
                            row,
                            col,
                            action: MouseAction::Release,
                            mods,
                        },
                        modes,
                    );
                }
            }
        }
        self.motion.buttons.clear();
        self.motion.last_motion = None;
        self.motion.capture_point = None;
        self.motion.program_at = None;
        self.motion.click = None;
        self.motion.link = None;
        if self.motion.hover.take().is_some() {
            self.redraw_scene();
        }
        let wheel = self.motion.wheel_idle.take().is_some();
        if self.motion.drag.take() == Some(Drag::Turn) || wheel {
            self.motion.refresh = true;
            self.redraw_scene();
        }
    }

    pub(super) fn set_modifiers(&mut self, mods: ModifiersState) {
        self.modifiers = mods;
        if mods != ModifiersState::CONTROL && self.motion.drag == Some(Drag::Turn) {
            self.cancel_pointer();
        }
        self.update_pointer_icon();
    }

    fn mouse_mods(&self) -> Mods {
        Mods {
            shift: self.modifiers.shift_key(),
            alt: self.modifiers.alt_key(),
            ctrl: self.modifiers.control_key(),
        }
    }

    /// What the program is told with `button`. Where Shift only says for whom a right click is, it is a plain one.
    fn told_mods(&self, button: Button) -> Mods {
        let mods = self.mouse_mods();
        Mods {
            shift: mods.shift && (button != Button::Right || !self.right_click_opens_menu()),
            ..mods
        }
    }

    fn mouse_modes(&self) -> InputModes {
        self.surfaces
            .tabs
            .as_ref()
            .filter(|_| self.tab_visible())
            .map_or_else(InputModes::default, Tab::mouse_modes)
    }

    fn track_owner(&mut self, modes: InputModes) {
        let owner = (modes.mouse != MouseMode::Off).then_some((
            modes.mouse,
            modes.sgr_mouse,
            modes.pixel_mouse,
        ));
        if self.motion.tracking != owner {
            self.cancel_pointer();
            self.motion.tracking = owner;
        }
    }

    pub(super) fn check_mouse_owner(&mut self) {
        if self.motion.drag.is_some() || self.motion.tracking.is_some() {
            self.track_owner(self.mouse_modes());
        }
    }

    fn content_point(&self) -> Option<Point> {
        let layout = self.pointer.layout();
        self.widget_pointer.point.filter(|&(x, y)| {
            self.shown()
                && self.focused
                && self.surfaces.owner().is_none()
                && self.surfaces.address.is_none()
                && !self.keyboard.page.active()
                && !self.pointer.held()
                && (0.0..f64::from(layout.size.0)).contains(&x)
                && (0.0..f64::from(layout.size.1)).contains(&y)
                && layout.zone(x, y) == Zone::Content
                && !self.widget_pointer.bars.row_hit(x, y)
        })
    }

    pub(super) fn hit(&self, presented: Presented) -> Option<(usize, usize)> {
        if self.tab_visible() {
            if self.presented_tab?.id != self.surfaces.tabs.as_ref()?.id {
                return None;
            }
        } else if self.presented_tab.is_some() {
            return None;
        }
        let (camera, grid) = presented?;
        camera.cell_at(self.content_point()?, grid)
    }

    fn report_at(&self, presented: Presented, modes: InputModes) -> Option<(usize, usize)> {
        let cell = self.hit(presented)?;
        if !modes.pixel_mouse {
            return Some(cell);
        }
        let (camera, grid) = presented?;
        camera.pixel_at(self.content_point()?, grid)
    }

    pub(super) fn pointer_icon(&self, presented: Presented) -> CursorIcon {
        if let Some(icon) = self.folder_cursor() {
            return icon;
        }
        if self.html_hover() {
            return CursorIcon::Pointer;
        }
        if self.focused
            && self.surfaces.owner().is_none()
            && self.pointer.zone() == Zone::Content
            && self.keyboard.page.over_arrow()
        {
            return CursorIcon::Pointer;
        }
        if !self.tab_visible() {
            return crate::input::cursor_icon(self.pointer.cursor());
        }
        if matches!(self.pointer.zone(), Zone::Resize(_)) {
            return crate::input::cursor_icon(self.pointer.cursor());
        }
        let (Some(cell), Some(view), Some(tab)) = (
            self.hit(presented),
            self.presented_tab,
            self.surfaces.tabs.as_ref(),
        ) else {
            return CursorIcon::Default;
        };
        tab.state.with(|s| {
            if tab.accepts_input()
                && s.term.modes().mouse() != MouseMode::Off
                && !self.modifiers.shift_key()
            {
                return CursorIcon::Default;
            }
            let Some(endpoint) = view.endpoint(s, cell) else {
                return CursorIcon::Default;
            };
            if s.term.hyperlink_at_point(endpoint).is_some()
                || s.term.detected_url_at_point(endpoint).is_some()
            {
                CursorIcon::Pointer
            } else {
                CursorIcon::Text
            }
        })
    }

    pub(super) fn update_pointer_icon(&mut self) {
        let presented = self.renderer.as_ref().and_then(Renderer::last_presented);
        if self.window.is_none() {
            return;
        }
        self.update_hover(presented);
        let icon = self.pointer_icon(presented);
        if self.motion.cursor.replace(icon) != Some(icon) {
            self.window.as_ref().unwrap().set_cursor(icon);
        }
    }

    // Copy under the same lock as the endpoint lookup. A program cannot
    // substitute an unseen address between presentation and a gesture.
    fn link_here(&self, presented: Presented) -> Option<LinkPress> {
        self.link_under(presented, false, viewer::Target::at)
    }

    /// `any` asks also where a program takes the mouse, for a menu that is Xiu's all the same.
    fn link_under(
        &self,
        presented: Presented,
        any: bool,
        read: impl Fn(&xiu_term::Term, Endpoint) -> Option<viewer::Target>,
    ) -> Option<LinkPress> {
        let cell = self.hit(presented)?;
        let at = self.content_point()?;
        let view = self.presented_tab?;
        let tab = self.surfaces.tabs.as_ref()?;
        tab.state.with(|s| {
            if view.generation != s.term.generation()
                || (!any
                    && tab.accepts_input()
                    && s.term.modes().mouse() != MouseMode::Off
                    && !self.modifiers.shift_key())
            {
                return None;
            }
            let endpoint = view.endpoint(s, cell)?;
            Some(LinkPress {
                at,
                endpoint,
                target: read(&s.term, endpoint)?,
                id: s
                    .term
                    .hyperlink_at_point(endpoint)
                    .and_then(|l| l.id.clone()),
            })
        })
    }

    fn update_hover(&mut self, presented: Presented) {
        let hover = self
            .link_under(presented, false, viewer::Target::address)
            .map(|p| viewer::hover(&p.target.uri));
        if self.motion.hover != hover {
            self.motion.hover = hover;
            self.redraw_scene();
        }
    }

    pub(super) fn scene_pointer(&mut self, event: &WindowEvent, presented: Presented, now: u64) {
        if !self.shown()
            || !self.focused
            || self.surfaces.owner().is_some()
            || self.keyboard.page.active()
            || self.surfaces.address.is_some()
        {
            self.cancel_pointer();
            return;
        }
        if matches!(event, WindowEvent::CursorLeft { .. }) {
            if self.captures_pointer() {
                self.update_hover(None);
            } else {
                self.cancel_pointer();
            }
            return;
        }
        self.route_pointer(event, presented, now, self.mouse_modes());
        if matches!(event, WindowEvent::CursorMoved { .. }) {
            self.update_hover(presented);
        }
    }

    /// Whether a right click opens Xiu's menu over a program that takes the mouse, and Shift gives it to the program.
    fn right_click_opens_menu(&self) -> bool {
        self.shell
            .as_ref()
            .is_none_or(|shell| shell.right_click() == controls::RightClick::Menu)
    }

    /// Whether the program in front has this event, given that it takes the mouse.
    fn for_program(&self, action: MouseAction, button: Button) -> bool {
        let shift = self.modifiers.shift_key();
        match action {
            _ if button != Button::Right || !self.right_click_opens_menu() => {
                self.motion.drag == Some(Drag::Program) || !shift
            }
            MouseAction::Press => shift,
            // Only with its press.
            _ => self.motion.buttons.contains(&button),
        }
    }

    fn route_pointer(
        &mut self,
        event: &WindowEvent,
        presented: Presented,
        now: u64,
        modes: InputModes,
    ) {
        self.track_owner(modes);
        let (action, button) = match event {
            WindowEvent::MouseInput { state, button, .. } => {
                let Some(button) = crate::input::terminal_button(*button) else {
                    return;
                };
                (
                    if *state == ElementState::Pressed {
                        MouseAction::Press
                    } else {
                        MouseAction::Release
                    },
                    button,
                )
            }
            WindowEvent::CursorMoved { .. } => (MouseAction::Motion, Button::None),
            _ => return,
        };
        if let Some(at) = self.widget_pointer.point {
            self.motion.capture_point = Some(at);
        }
        let selecting = matches!(self.motion.drag, Some(Drag::Select(_)));
        if !selecting && modes.mouse != MouseMode::Off && self.for_program(action, button) {
            self.program_pointer(presented, modes, now, action, button);
            return;
        }
        if button != Button::Left && action != MouseAction::Motion {
            self.motion.click = None;
            if action == MouseAction::Press
                && self.motion.drag.is_none()
                && self.hit(presented).is_some()
            {
                match button {
                    Button::Right if self.tab_visible() => {
                        self.terminal_menu(
                            now,
                            self.content_point().unwrap(),
                            self.link_under(presented, true, viewer::Target::at)
                                .map(|p| p.target),
                        );
                        self.redraw_scene();
                    }
                    // The text of Root has nothing of a terminal to offer.
                    Button::Right => {
                        self.open_menu();
                        self.follow_overlay();
                        self.redraw_scene();
                    }
                    Button::Middle
                        if self.tab_visible()
                            && self.surfaces.tabs.as_ref().is_some_and(Tab::accepts_input) =>
                    {
                        if let Some(text) = self.clipboard.read_primary() {
                            self.paste_in_tab(now, &text);
                            self.follow_overlay();
                            self.redraw_scene();
                        }
                    }
                    _ => {}
                }
            }
            return;
        }
        if !selecting && self.modifiers == ModifiersState::CONTROL {
            match action {
                MouseAction::Press => self.motion.link = self.link_here(presented),
                MouseAction::Motion if self.motion.link.is_some() => {
                    // Keep the scene still for finger jitter. Once outside the
                    // native click rectangle the entire gesture belongs to it.
                    if self.link_click(presented).is_some() {
                        return;
                    }
                    self.motion.link = None;
                }
                MouseAction::Release if self.motion.drag == Some(Drag::Turn) => {
                    let target = self.link_click(presented).map(|p| p.target);
                    self.motion.link = None;
                    if let Some(target) = target {
                        self.follow_link(now, target);
                    }
                }
                _ => {}
            }
            if self.hit(presented).is_some() || action == MouseAction::Release {
                self.turn(action);
            }
        } else if self.tab_visible()
            && self.select_pointer(presented, now, action)
            && action == MouseAction::Release
        {
            self.publish_selection();
        }
    }

    fn link_click(&self, presented: Presented) -> Option<LinkPress> {
        let press = self.motion.link.as_ref()?;
        self.link_here(presented).filter(|p| {
            p.target.uri == press.target.uri
                && p.id == press.id
                && (p.endpoint == press.endpoint || p.id.is_some())
                && self.pointer.repeat_click(0., press.at, p.at)
        })
    }

    fn turn(&mut self, action: MouseAction) {
        let input = match action {
            MouseAction::Press => {
                self.motion.click = None;
                Input::LeftDown(self.content_point().unwrap())
            }
            MouseAction::Motion if self.motion.drag == Some(Drag::Turn) => {
                Input::Move(self.content_point().unwrap())
            }
            MouseAction::Release if self.motion.drag == Some(Drag::Turn) => Input::LeftUp,
            _ => return,
        };
        let pose = self.scene.pose();
        if self.scene.input(input, Chord::Ctrl, false) {
            match action {
                MouseAction::Press => self.motion.drag = Some(Drag::Turn),
                MouseAction::Motion if self.scene.pose() != pose => {
                    self.motion.refresh = false;
                    self.redraw_scene();
                }
                MouseAction::Motion => {}
                MouseAction::Release => {
                    self.motion.drag = None;
                    self.motion.wheel_idle = None;
                    self.motion.refresh = true;
                    self.redraw_scene();
                }
            }
        }
    }

    fn program_pointer(
        &mut self,
        presented: Presented,
        modes: InputModes,
        now: u64,
        action: MouseAction,
        mut button: Button,
    ) {
        let captured = self.motion.drag == Some(Drag::Program);
        let at = self.report_at(presented, modes).or_else(|| {
            if !captured || action == MouseAction::Press {
                return None;
            }
            let (camera, grid) = presented?;
            let (pixels, _) = camera.drag_pixel(self.motion.capture_point?, grid)?;
            Some(if modes.pixel_mouse {
                pixels
            } else {
                (
                    pixels.0 / grid.cell.height as usize,
                    pixels.1 / grid.cell.width as usize,
                )
            })
        });
        let at = if action == MouseAction::Release {
            at.or(self.motion.program_at)
        } else {
            at
        };
        if action == MouseAction::Motion {
            button = self.motion.buttons.last().copied().unwrap_or(Button::None);
        } else {
            self.motion.click = None;
            self.motion.last_motion = None;
            let held = self.motion.buttons.contains(&button);
            if (action == MouseAction::Release) != held {
                return;
            }
            if held {
                self.motion.buttons.retain(|b| *b != button);
                if self.motion.buttons.is_empty() {
                    self.motion.drag = None;
                    self.motion.program_at = None;
                }
            }
        }
        let Some((mut row, mut col)) = at else {
            self.motion.last_motion = None;
            return;
        };
        if captured && action != MouseAction::Press && !modes.sgr_mouse && !modes.pixel_mouse {
            row = row.min(LEGACY_MOUSE_MAX_CELL);
            col = col.min(LEGACY_MOUSE_MAX_CELL);
        }
        if captured && action == MouseAction::Motion {
            self.motion.program_at = Some((row, col));
        }
        let mods = self.told_mods(button);
        let event = MouseInput {
            button,
            row,
            col,
            action,
            mods,
        };
        if self.motion.last_motion == Some(event) {
            return;
        }
        if let Some(tab) = self.surfaces.tabs.as_mut()
            && tab.mouse(now, event, modes)
        {
            match action {
                MouseAction::Press => {
                    self.motion.buttons.push(button);
                    self.motion.drag = Some(Drag::Program);
                }
                MouseAction::Motion => self.motion.last_motion = Some(event),
                MouseAction::Release => {}
            }
            if self.motion.drag == Some(Drag::Program) {
                self.motion.program_at = Some((row, col));
            }
        }
    }

    fn select_pointer(&mut self, presented: Presented, now: u64, action: MouseAction) -> bool {
        if action == MouseAction::Press {
            if self.motion.drag.is_none() && self.start_selection(presented, now).is_none() {
                self.motion.click = None;
            }
            return false;
        }
        let Some(Drag::Select(mut drag)) = self.motion.drag else {
            return false;
        };
        self.motion.drag = None;
        let changed = self.move_selection(presented, now, action, &mut drag);
        if let Some(changed) = changed {
            if action != MouseAction::Release {
                self.motion.drag = Some(Drag::Select(drag));
            }
            if changed {
                self.redraw_scene();
            }
            true
        } else {
            self.motion.click = None;
            false
        }
    }

    fn start_selection(&mut self, presented: Presented, now: u64) -> Option<()> {
        let (cell, at, view) = (
            self.hit(presented)?,
            self.content_point()?,
            self.presented_tab?,
        );
        self.leave_mark();
        let tab = self.surfaces.tabs.as_ref()?;
        let mods = self.mouse_mods();
        let last = self.motion.click.take();
        let (drag, click) = tab.state.with(|s| {
            let before = s.term.selection().copied();
            let block =
                mods.alt || (mods.shift && before.is_some_and(|sel| sel.kind == SelKind::Block));
            let p = view.selection_endpoint(
                s,
                cell,
                if block {
                    SelKind::Block
                } else {
                    SelKind::Chars
                },
            )?;
            let last = last.filter(|c| {
                c.endpoint == p
                    && self
                        .pointer
                        .repeat_click(now as f64 - c.when as f64, c.at, at)
            });
            let kind = match (mods.alt, last.map(|c| c.kind)) {
                (true, _) => SelKind::Block,
                (_, Some(SelKind::Chars)) => SelKind::Words,
                (_, Some(SelKind::Words)) => SelKind::Lines,
                _ => SelKind::Chars,
            };
            let (anchor, extend) = match before {
                Some(sel) if mods.shift && kind == SelKind::Chars => {
                    s.term.select_extend(p);
                    (
                        Endpoint {
                            col: sel.anchor.col.min(s.term.cols() - 1),
                            ..sel.anchor
                        },
                        true,
                    )
                }
                _ => {
                    s.term.select_start(p, kind);
                    (p, false)
                }
            };
            Some((
                SelectionDrag {
                    view,
                    anchor,
                    clear_on_click: !extend && kind == SelKind::Chars,
                    scroll: None,
                    scrolled: false,
                },
                Click {
                    when: now,
                    at,
                    endpoint: p,
                    kind,
                },
            ))
        })?;
        self.motion.drag = Some(Drag::Select(drag));
        self.motion.click = Some(click);
        self.redraw_scene();
        Some(())
    }

    fn move_selection(
        &mut self,
        presented: Presented,
        now: u64,
        action: MouseAction,
        drag: &mut SelectionDrag,
    ) -> Option<bool> {
        let tab = self
            .surfaces
            .tabs
            .as_ref()
            .filter(|t| t.id == drag.view.id)?;
        let at = self.motion.capture_point?;
        let (camera, grid) = presented?;
        let ((y, x), outside) = camera.drag_pixel(at, grid)?;
        let cell = (y / grid.cell.height as usize, x / grid.cell.width as usize);
        let view = self.presented_tab.filter(|v| v.id == tab.id)?;
        tab.state.with(|s| {
            if !drag.valid(s) {
                return None;
            }
            let before = *s.term.selection()?;
            let (up, down) = (outside < 0.0, outside > 0.0);
            let (first, live) = (s.term.first_line(), s.term.line_of(0, 0));
            let top = s.scroll.anchor.unwrap_or(live).clamp(first, live);
            let moving = (up && top > first) || (down && top < live);
            let old = drag.scroll.take();
            if !drag.view.alt && moving && action != MouseAction::Release {
                let rows = (outside.abs() / f64::from(grid.cell.height)).ceil() as usize;
                drag.scroll = Some(DragScroll {
                    cell,
                    up,
                    rows: rows.clamp(1, DRAG_SCROLL_MAX_ROWS) as u64,
                    due: old
                        .filter(|edge| edge.up == up)
                        .map_or(now.saturating_add(DRAG_SCROLL_MS), |edge| edge.due),
                });
            }
            let view = if drag.scrolled && (up || down) {
                PresentedTab { top, ..view }
            } else {
                view
            };
            let p = view.selection_endpoint(
                s,
                selection_cell(cell, grid.cols, before.kind, outside),
                before.kind,
            )?;
            if self.motion.click.is_some_and(|c| {
                c.endpoint != p || up || down || !self.pointer.repeat_click(0., c.at, at)
            }) {
                self.motion.click = None;
                drag.clear_on_click = false;
            }
            if drag.clear_on_click && action == MouseAction::Release {
                s.term.clear_selection();
            } else if self.motion.click.is_none() {
                s.term.select_extend(p);
            }
            Some(s.term.selection() != Some(&before))
        })
    }

    pub(super) fn tick_selection(&mut self, now: u64) -> bool {
        let Some(Drag::Select(mut drag)) = self.motion.drag else {
            return false;
        };
        self.check_mouse_owner();
        if !matches!(self.motion.drag, Some(Drag::Select(_))) {
            return false;
        }
        let Some(tab) = self.surfaces.tabs.as_ref().filter(|t| {
            t.id == drag.view.id
                && self.tab_visible()
                && self.focused
                && self.surfaces.owner().is_none()
        }) else {
            self.cancel_pointer();
            return false;
        };
        let step = tab.state.with(|s| {
            if !drag.valid(s) {
                return None;
            }
            let Some(edge) = drag.scroll else {
                return Some(false);
            };
            if now < edge.due {
                return Some(false);
            }
            let (first, live) = (s.term.first_line(), s.term.line_of(0, 0));
            let top = s.scroll.anchor.unwrap_or(live).clamp(first, live);
            let next = if edge.up {
                top.saturating_sub(edge.rows).max(first)
            } else {
                top.saturating_add(edge.rows).min(live)
            };
            let kind = s.term.selection()?.kind;
            let outside = if edge.up { -1.0 } else { 1.0 };
            let cell = selection_cell(edge.cell, s.term.cols(), kind, outside);
            let p = s
                .term
                .view_selection_point(next + cell.0 as u64, cell.1, kind)?;
            s.scroll.anchor = (next < live).then_some(next);
            s.scroll.new_output &= s.scroll.anchor.is_some();
            drag.scrolled = true;
            drag.scroll = (next != if edge.up { first } else { live }).then_some(DragScroll {
                due: now.saturating_add(DRAG_SCROLL_MS),
                ..edge
            });
            s.term.select_extend(p);
            Some(top != next)
        });
        self.motion.drag = step.map(|_| Drag::Select(drag));
        if step.is_none() {
            self.motion.click = None;
        }
        step.unwrap_or(false)
    }

    pub(super) fn scene_wheel(
        &mut self,
        delta: MouseScrollDelta,
        height: u32,
        program: bool,
        now: u64,
    ) -> bool {
        if self.modifiers != ModifiersState::CONTROL || self.content_point().is_none() {
            return false;
        }
        let pose = self.scene.pose();
        let lines = Wheel::scene_lines(delta, height);
        let consumed = self.scene.input(Input::Wheel(lines), Chord::Ctrl, program);
        if pose != self.scene.pose() {
            self.motion.link = None;
            self.motion.refresh = false;
            self.motion.wheel_idle = Some(now.saturating_add(WHEEL_IDLE_MS));
            self.redraw_scene();
        }
        consumed
    }

    pub(super) fn tab_wheel(&mut self, delta: MouseScrollDelta) {
        let presented = self.renderer.as_ref().and_then(Renderer::last_presented);
        self.tab_wheel_at(delta, presented, self.started.elapsed().as_millis() as u64);
    }

    fn tab_wheel_at(&mut self, delta: MouseScrollDelta, presented: Presented, now: u64) {
        self.route_wheel(delta, presented, now, self.mouse_modes());
    }

    fn route_wheel(
        &mut self,
        delta: MouseScrollDelta,
        presented: Presented,
        now: u64,
        mut modes: InputModes,
    ) {
        self.track_owner(modes);
        let mods = self.mouse_mods();
        if mods.shift && modes.mouse != MouseMode::Off {
            // Borrow the wheel for history during a local selection. Even
            // alternate-scroll keys would leak the gesture to the program.
            modes.mouse = MouseMode::Off;
            modes.pixel_mouse = false;
            modes.alt_scroll = false;
        }
        let (Some((_, grid)), Some(at)) = (presented, self.report_at(presented, modes)) else {
            return;
        };
        let program = modes.mouse != MouseMode::Off;
        let cell = grid.cell;
        if self.scene_wheel(delta, cell.height, program, now) || (!program && mods.ctrl) {
            return;
        }
        let rows = self.wheel.rows(delta, cell.height);
        let cols = self.horizontal_wheel.columns(delta, cell.width);
        if let Some(tab) = self.surfaces.tabs.as_mut() {
            tab.wheel(now, (cols, rows), Some(at), mods, modes);
        }
    }
}

fn selection_cell(
    (row, col): (usize, usize),
    cols: usize,
    kind: SelKind,
    outside: f64,
) -> (usize, usize) {
    let col = if kind == SelKind::Block || outside == 0.0 {
        col
    } else if outside < 0.0 {
        0
    } else {
        cols - 1
    };
    (row, col)
}

#[cfg(test)]
mod tests;
