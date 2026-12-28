//! Xiu's local window: "Liminal 修", smaller than the screen, where it was last left (or 2/3 of the
//! work area, centred), drawn with Vulkan or else OpenGL; its surface shows the window's own
//! console, a native terminal without a tab, or the terminal of a tab, or Root, the line shell.
//! The console starts on first show. Root stays available through Ctrl+Shift+X and the menu, and
//! carries host notices. The window follows resizes and the monitor's scale, and keeps its place
//! for the next run when closed (by its close button or `exit`). Behind the text the animation
//! moves (`xiu_core::mystify`): while it runs each presented frame asks for the next, paced to the
//! display by the surface's vsync; minimised or occluded, nothing is drawn. In the upper-left
//! corner a circle shows or hides the shell's text (`xiu_core::overlay`): clicked, tapped, or by
//! Ctrl+Shift+`; the text starts visible. While hidden, nothing typed reaches the shell and the
//! input method is off. Beside it are the window's controls (`xiu_core::controls`): a green
//! triangle minimises the window, a blue square maximises it or restores it, and a yellow X closes
//! it, the way the OS's close request goes (the place kept, a clean exit). F13 to F16 press the
//! four, from left to right, as a click does. The window has no OS title bar or frame: it is
//! moved by dragging its top strip (a double click there maximises or restores it) and resized
//! from a border along its edges.

use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use winit::application::ApplicationHandler;
use winit::dpi::{LogicalSize, PhysicalPosition, PhysicalSize};
use winit::event::{Ime, KeyEvent, WindowEvent};
#[cfg(not(target_os = "linux"))]
use winit::event_loop::EventLoop;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoopProxy};
use winit::keyboard::ModifiersState;
use winit::window::{Window, WindowId};

use xiu_core::backend::{BACKEND_ENV, attempt_order};
use xiu_core::controls::{self, Action, Layout, Outcome, Pointer};
use xiu_core::frame::{
    ATTEMPTS, FIRST_FRAME_TRIES, FirstFrame, FirstStep, FrameOutcome, MAX_MISSES_IN_A_ROW, Misses,
    Next, retry_due,
};
#[cfg(not(target_os = "linux"))]
use xiu_core::geometry::opening_place;
use xiu_core::geometry::{scale_frame, should_draw};
use xiu_core::grid::{Console, cell_origin};
#[cfg(target_os = "linux")]
use xiu_core::linux::Backend;
use xiu_core::menu::{self, Menu, MenuOutcome};
use xiu_core::mystify::keeps_drawing;
use xiu_core::overlay::{self, Follow};
use xiu_core::profile_store::ProfileStore;
use xiu_core::redact::ImeDescription;
use xiu_core::scene::Scene;
use xiu_core::shell::{Effect, Shell, ShellInfo};
use xiu_core::state::{PlaceStore, open_store, state_location};
use xiu_core::title::{APP_TITLE, no_renderer_message, tab_window_title, window_title};
use xiu_core::wake::{UserEvent, WakeSender};
use xiu_core::{Frame, Observed, PlaceTracker, RenderBackend, RevealPlan};
use xiu_pty::Size;
use xiu_render::fonts::system_glyphs;
use xiu_render::{CellLook, Errors, Renderer, TermExtras};
use xiu_term::keyboard::Activity;

use crate::input::{
    KeyContext, TabKey, Wheel, direction, ime, is_paste, pointer, preedit_caret, route_tab_key,
    shell_key,
};
use crate::keyboard::{Keyboard, Route, Stroke};
use crate::recover::{EXIT_LIMIT, Fault, Kind, Rebuild, Trace, Watchdog, guarded};
use crate::tab::shutdown::{Budget, Sessions, Shutdown};
use crate::tab::{
    CONSOLE, StartError, Starter, SystemStarter, Tab,
    io::{self, CloseAction, CloseTarget},
};
use crate::{account, monitors, notice, os};

#[path = "tab/widget_input.rs"]
mod widget_input;
use widget_input::{Owner, WidgetPointer};
mod access;
mod address;
mod blink;
#[cfg(test)]
mod bridge_tests;
mod context;
mod copy;
#[path = "window/drop.rs"]
mod file_drop;
#[cfg(feature = "page")]
mod files;
mod find;
mod frames;
#[cfg(feature = "page")]
mod html;
#[cfg(not(feature = "page"))]
#[path = "window/without_pages.rs"]
mod html;
#[cfg(test)]
mod ime_tests;
mod newtab;
mod programs;
mod raise;
mod ring;
mod row;
mod scene_input;
mod see_through;
mod tabs;
mod viewer;
mod visuals;
use scene_input::{PresentedTab, SceneMotion};
use tabs::{ROOT, Tabs};

/// The exit code when neither Vulkan nor OpenGL could draw.
pub const EXIT_NO_RENDERER: i32 = 2;
/// The exit code when the window could not be made at all.
pub const EXIT_NO_WINDOW: i32 = 3;
/// The exit code when Xiu itself failed: a panic, or an exit that hung and was cut short.
const EXIT_FAULT: i32 = 4;
/// How soon the first frame is tried again while the window is still off the screen.
const FIRST_FRAME_RETRY: Duration = Duration::from_millis(16);

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum Front {
    /// Xiu's own command line.
    #[default]
    Root,
    /// The terminal of a tab, or the console.
    Tab,
}

#[derive(Default)]
pub(crate) struct Surfaces {
    pub(crate) tabs: Tabs,
    blink: blink::Blink,
    access: access::Access,
    message: Option<String>,
    page_name: Option<String>,
    page_notice: Option<String>,
    /// What a key just changed, and until when that stands in the bottom line.
    sign: Option<(String, u64)>,
    address: Option<address::Address>,
    pub(crate) front: Front,
    /// The tab a frame is being prepared from; still set afterwards when that panicked, or when the graphics library
    /// reported an error meanwhile.
    preparing: Option<u64>,
    /// The overlay is hidden, but its text is still drawn: it is going off (`visuals`).
    fading: bool,
    /// The console, while its text goes off over the page that is in front already.
    leaving: Option<u64>,
    /// What comes to the front now is switched: over a page the text comes and goes with the effect.
    plays: bool,
    /// The console has just started. Until then its first text is waited for.
    text_due: Option<u64>,
    /// The root's text as it was last drawn while shown: what is drawn of it while it goes off.
    root_shown: Option<xiu_core::shell::View>,
    attempted: bool,
    /// Root was asked for before the console had started: it is what is seen first, then.
    root_first: bool,
    /// The text was never brought up by hand, so a window without it says how.
    tip: bool,
    /// A new tab is a page on which one picks its session, and the window is never without a tab. Not in a build
    /// without pages.
    picks: bool,
    /// The window opens with the default profile's session.
    default_first: bool,
    /// What was in front before what is there now: a tab, the console or Root.
    before: Option<u64>,
    /// The console was seen, and has printed something since then.
    console_seen: bool,
    news: bool,
    sessions: Sessions,
    menu: Option<Menu>,
    preferences_parent: Option<Menu>,
    find: Option<find::Find>,
    mark: Option<copy::Mark>,
    times: Option<u64>,
    /// The figure at the upper right, while it is on.
    frames: Option<Box<frames::Frames>>,
    /// The right side of the row of tabs, and the programs in the tabs.
    pub(crate) row: row::Row,
}

impl Surfaces {
    pub(crate) fn restart<P: Send + Sync + 'static>(
        &mut self,
        size: impl Into<io::GridSize>,
        program: crate::tab::Program<'_>,
        wakes: WakeSender<P>,
    ) -> Result<(), StartError> {
        if let Some(tab) = self.tabs.as_mut() {
            tab.restart(size, program, wakes)?;
            self.sessions.register(tab);
        }
        Ok(())
    }

    pub(crate) fn remove_tab(&mut self, id: u64) {
        self.sessions.remove(id);
        self.tabs.remove(id);
    }

    pub(crate) fn get_mut(&mut self, id: u64) -> Option<&mut Tab> {
        self.tabs.by_id_mut(id)?.pty.as_mut()
    }

    fn frame<R, P, O>(
        &mut self,
        shown: bool,
        focused: bool,
        now: u64,
        renderer: &mut R,
        prepare: impl FnOnce(&mut R, &xiu_term::Term, CellLook, &TermExtras<'_>) -> P,
        present: impl FnOnce(&mut R, P, &Self) -> O,
    ) -> FrameInput<O> {
        let slot = match self.leaving.filter(|_| self.fading && !shown) {
            Some(id) => self.tabs.by_id_mut(id),
            None => self.tabs.current_mut(),
        };
        let Some(tab) = slot.and_then(|slot| slot.pty.as_mut()) else {
            self.blink.restart();
            self.access.retain_focus(None);
            return FrameInput::Root;
        };
        let id = tab.id;
        if tab.undrawable() {
            self.blink.restart();
            self.access.retain_focus(None);
            return FrameInput::Root;
        }
        self.access
            .retain_focus((shown && focused && self.front == Front::Tab).then_some(id));
        let mut hold = None;
        let frame = tab.state.with(|s| {
            let began = Instant::now();
            let modes = s.term.modes();
            let held = tab.io.held(now, s.term.synchronized_update());
            if held && !shown {
                // Its picture is held back, so nothing of it can be drawn going off: it is gone
                // at once, as it was before the text went off like a tube television's.
                self.fading = false;
            }
            let phase = self.blink.sample(
                now,
                id,
                &s.term,
                s.scroll.anchor,
                shown && focused && self.front == Front::Tab && !held,
            );
            let look = (!held).then_some(CellLook {
                identity: id,
                cursor_visible: modes.cursor_visible,
                blink_on: phase.on,
            });
            match frame_input(shown || self.fading, self.front, look) {
                FrameInput::Tab(look) => {
                    self.preparing.replace(id);
                    // Search the exact generation being prepared, including output
                    // that landed after the most recent key or wake.
                    if let Some(find) = &mut self.find {
                        find.refresh(s);
                    }
                    let find = self.find.as_ref();
                    let extras = TermExtras {
                        focused,
                        scroll_top: s.scroll.anchor,
                        history_epoch: s.history_epoch,
                        new_output: s.scroll.new_output && !s.term.alt_screen(),
                        preedit: tab.preedit.as_ref().map_or("", |(text, _)| text.as_str()),
                        preedit_caret: tab
                            .preedit
                            .as_ref()
                            .map_or(0, |(text, range)| preedit_caret(text, *range)),
                        times: self.times,
                        matches: find.map_or(&[], |f| f.matches.as_slice()),
                        current_match: find.and_then(|f| f.current_match()),
                    };
                    if shown {
                        // A reader is told of text that is shown, not of text going off.
                        self.access.prepare(id, &s.term, &extras);
                    }
                    let prepared = prepare(renderer, &s.term, look, &extras);
                    self.blink.drew(phase);
                    self.preparing = None;
                    hold = Some(began.elapsed());
                    FrameInput::Tab(prepared)
                }
                FrameInput::Root => FrameInput::Root,
                FrameInput::Hold => FrameInput::Hold,
            }
        });
        if let Some(hold) = hold {
            log::trace!("term.hold tab={id} ms={:.3}", hold.as_secs_f64() * 1000.0);
        }
        match frame {
            FrameInput::Tab(prepared) => {
                let began = Instant::now();
                let outcome = present(renderer, prepared, self);
                log::trace!(
                    "frame.present tab={id} ms={:.3}",
                    began.elapsed().as_secs_f64() * 1000.0
                );
                if let Some(tab) = self.get_mut(id) {
                    tab.drawn();
                }
                FrameInput::Tab(outcome)
            }
            FrameInput::Root => FrameInput::Root,
            FrameInput::Hold => FrameInput::Hold,
        }
    }
}

impl Surfaces {
    /// The root's text while it goes off: as it was last drawn while shown.
    fn root_fading(&self) -> Option<xiu_core::shell::View> {
        self.root_shown.clone().filter(|_| self.fading)
    }

    /// The root's frame was drawn from `view`, the root's own text if `own` (shown, and no page
    /// over it): kept for the moment in which it goes off, and no longer than that.
    fn root_drawn(&mut self, view: xiu_core::shell::View, own: bool) {
        if own && self.front == Front::Root {
            self.root_shown = Some(view);
        } else if !self.fading {
            self.root_shown = None;
        }
    }
}

#[derive(Debug, PartialEq)]
enum FrameInput<T> {
    Root,
    Tab(T),
    Hold,
}

fn frame_input<T>(shown: bool, front: Front, tab: Option<T>) -> FrameInput<T> {
    if shown && front == Front::Tab {
        tab.map_or(FrameInput::Hold, FrameInput::Tab)
    } else {
        FrameInput::Root
    }
}

fn change_title(last: &mut String, title: String, set: impl FnOnce(&str)) {
    if *last != title {
        set(&title);
        *last = title;
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RepeatIn {
    Widget(Owner, u64),
    Find,
    Html,
    Never,
}

/// Who took a pointer event, and what is left to do with the event loop.
enum Pointed {
    Page,
    Taken,
    Widget(MenuOutcome),
    Window(Outcome),
}

struct Xiu<P = EventLoopProxy<UserEvent>> {
    /// Workers clone this handle when their tab or command queue is attached.
    events: WakeSender<P>,
    visuals: os::VisualSettings,
    #[cfg(target_os = "linux")]
    desktop: Option<os::Monitor>,
    store: Rc<dyn PlaceStore>,
    /// The session profiles and Root's layout of this account.
    profiles: ProfileStore,
    #[cfg(windows)]
    end_subclass: Option<os::EndSubclass>,
    #[cfg(windows)]
    end_complete: Arc<std::sync::atomic::AtomicBool>,
    /// The tabs are ending: the window was closed, or the system asked for it. Nothing else is answered any more.
    shutdown: Option<Shutdown>,
    order: Vec<RenderBackend>,
    window: Option<Arc<Window>>,
    clipboard: copy::Clipboard,
    #[cfg(test)]
    viewer_actions: Vec<xiu_term::ViewerAction>,
    /// The files that the system's own programs were asked to open.
    #[cfg(all(test, feature = "page"))]
    opened_files: Vec<std::path::PathBuf>,
    menu_link: Option<viewer::Target>,
    /// Links that another program was asked to open, and did not.
    unopened: viewer::Unopened,
    html: html::Html,
    renderer: Option<Renderer>,
    ground: see_through::Ground,
    scene: Scene,
    motion: SceneMotion,
    file_drop: file_drop::FileDrop,
    programs: programs::Programs,
    /// Which tab, if any, owns the renderer's last presented grid.
    presented_tab: Option<PresentedTab>,
    /// The place to keep, followed as the window moves, resizes, maximises and minimises.
    tracker: Rc<Cell<PlaceTracker>>,
    /// How the window comes on the screen.
    plan: RevealPlan,
    /// Whether the window is cloaked now (Windows).
    cloaked: bool,
    #[cfg(target_os = "linux")]
    backend: Backend,
    /// Whether the window is on the screen (its first frame presented).
    revealed: bool,
    first: FirstFrame,
    /// When the first frame is tried again (none: at the next wake).
    first_retry_at: Option<Instant>,
    misses: Misses,
    /// Whether the last frame found the graphics device gone (a driver reset or update).
    device_lost: bool,
    /// Whether the window's surface stayed lost over many frames, on a device that is still there.
    surface_lost: bool,
    /// Where the renderer failed while it was resized or told something, outside a frame.
    renderer_fault: Option<Fault>,
    /// What the graphics library reported of the renderer's device without being asked.
    graphics: Option<Errors>,
    rebuild: Rebuild,
    /// The file about the latest failure.
    trace: Trace,
    /// The shell the surface shows, made once the renderer is known (`backend` names it).
    shell: Option<Shell>,
    surfaces: Surfaces,
    focused: bool,
    raise: raise::Raise,
    composing: bool,
    discard_ime_commit: bool,
    /// What is composed, to know it again if it is committed after it was cancelled.
    composed: String,
    /// A cancelled composition's text, until the user goes on.
    cancelled: Option<String>,
    /// Physical presses captured through release. A widget ticket allows its
    /// navigation to repeat in that widget; a one-shot shortcut has no ticket.
    chrome_keys: HashMap<String, RepeatIn>,
    last_title: String,
    keyboard: Keyboard,
    wheel: Wheel,
    horizontal_wheel: Wheel,
    modifiers: ModifiersState,
    exit_code: i32,
    startup_error: Option<String>,
    /// Whether the animation starts on (`--no-animation`: off); the shell's `mystify` after.
    animation: bool,
    /// The text switched on and off as a tube television does it (`visuals`): none until the
    /// first frame, which starts at rest.
    tube: Option<overlay::Tube>,
    /// Whether that is wanted at all: the window's kept `effect`, on unless it says off.
    tube_effect: bool,
    /// The animation's time is counted from here.
    started: Instant,
    /// Whether the OS says the window cannot be seen (covered, or on another desktop).
    occluded: bool,
    /// The symbols, the top strip and the border: the pointer over them, a press or a touch that
    /// began on a symbol, whether the window is maximised.
    pointer: Pointer,
    widget_pointer: WidgetPointer,
    bar_press: Option<(winit::event::MouseButton, address::Bar)>,
    /// The input method, allowed while the shell's text is shown and off while it is hidden.
    ime: Follow,
    /// The refresh rate the schemes were last told, and whether a drawn frame asks again (a Wayland
    /// surface names its monitor only once it is on the screen).
    refresh: crate::schemes::RefreshAsk,
    scheme_write_warned: bool,
    /// Set once the window closes. Declared last: it also covers the drops of all the above.
    closing: Option<Watchdog>,
}

impl<P: Clone + Send + Sync + 'static> Xiu<P> {
    fn new(
        events: WakeSender<P>,
        store: Box<dyn PlaceStore>,
        order: Vec<RenderBackend>,
        animation: bool,
    ) -> Self {
        // kept beside the place and the scheme; on where nothing is kept
        let tube_effect = store.load_effect().ok().flatten().unwrap_or(true);
        Xiu {
            events,
            visuals: os::VisualSettings::default(),
            #[cfg(target_os = "linux")]
            desktop: None,
            store: Rc::from(store),
            profiles: ProfileStore::default(),
            #[cfg(windows)]
            end_subclass: None,
            #[cfg(windows)]
            end_complete: Arc::default(),
            shutdown: None,
            order,
            window: None,
            clipboard: copy::Clipboard::default(),
            #[cfg(test)]
            viewer_actions: Vec::new(),
            #[cfg(all(test, feature = "page"))]
            opened_files: Vec::new(),
            menu_link: None,
            unopened: Default::default(),
            html: html::Html::default(),
            renderer: None,
            ground: Default::default(),
            scene: Scene::default(),
            motion: SceneMotion::default(),
            file_drop: file_drop::FileDrop::default(),
            programs: programs::Programs::default(),
            presented_tab: None,
            tracker: Rc::default(),
            plan: RevealPlan::new(false, false),
            cloaked: false,
            #[cfg(target_os = "linux")]
            backend: Backend::X11,
            revealed: false,
            first: FirstFrame::new(),
            first_retry_at: None,
            misses: Misses::new(),
            device_lost: false,
            surface_lost: false,
            renderer_fault: None,
            graphics: None,
            rebuild: Rebuild::default(),
            trace: Trace::default(),
            shell: None,
            surfaces: Surfaces::default(),
            focused: false,
            raise: raise::Raise::default(),
            composing: false,
            discard_ime_commit: false,
            composed: String::new(),
            cancelled: None,
            chrome_keys: HashMap::new(),
            last_title: APP_TITLE.into(),
            keyboard: Keyboard::default(),
            wheel: Wheel::default(),
            horizontal_wheel: Wheel::default(),
            modifiers: ModifiersState::empty(),
            exit_code: 0,
            startup_error: None,
            animation,
            tube: None,
            tube_effect,
            started: Instant::now(),
            occluded: false,
            pointer: Pointer::new(Layout::default(), os::double_click()),
            widget_pointer: WidgetPointer::default(),
            bar_press: None,
            ime: Follow::new(overlay::SHOWN_AT_START),
            refresh: crate::schemes::RefreshAsk::default(),
            scheme_write_warned: false,
            closing: None,
        }
    }

    /// Tells the schemes the refresh of the monitor the window is on (winit's rate of the
    /// monitor's current video mode): at the open, at the reveal, and after a move, a
    /// resize, a change of scale or the window seen again, which may have taken it to another
    /// monitor; while the monitor names no rate, the next drawn frames ask too
    /// ([`crate::schemes::RefreshAsk`]). Said again only when it changed.
    fn tell_refresh(&mut self) {
        self.refresh.rearm();
        self.ask_refresh();
    }

    /// Reads the monitor's rate and tells the schemes when it is news.
    fn ask_refresh(&mut self) {
        let Some(window) = &self.window else {
            return;
        };
        let rate = window
            .current_monitor()
            .and_then(|m| m.refresh_rate_millihertz());
        if !self.refresh.heard(rate) {
            return;
        }
        if let Some(renderer) = &mut self.renderer {
            renderer.scheme_refresh(self.refresh.seconds());
        }
    }

    fn fail(&mut self, event_loop: &ActiveEventLoop, code: i32, diagnostic: &str) {
        #[cfg(windows)]
        self.end_subclass.take();
        self.surfaces.access.leave();
        self.drop_renderer();
        self.window = None;
        self.close_sessions();
        if self.shell.is_none() {
            // Defer the notice until Classic has had a chance to take over.
            self.startup_error = Some(diagnostic.to_owned());
        } else {
            log::error!("{}", diagnostic.replace('\n', " "));
            #[cfg(target_os = "linux")]
            notice::startup(
                if self.revealed {
                    notice::Failure::Drawing
                } else {
                    notice::Failure::Frame
                },
                diagnostic,
                &self.trace.lines(),
            );
            #[cfg(not(target_os = "linux"))]
            notice::error(APP_TITLE, diagnostic);
        }
        self.exit_code = code;
        event_loop.exit();
    }

    /// A renderer on a lost device can panic as it goes, too.
    fn drop_renderer(&mut self) {
        self.end_html();
        self.graphics = None;
        let renderer = self.renderer.take();
        if let Err(fault) = guarded(|| drop(renderer)) {
            log::warn!(
                "the renderer failed again while it was dropped, at {}",
                fault.place
            );
        }
    }

    /// Hangs every tab up after a failure, and allows the usual retries and exit grace
    /// (about a second in all) before a notice is waited for.
    fn close_sessions(&self) {
        let clock = Instant::now();
        let mut plan = Shutdown::start(
            &self.surfaces.sessions,
            Budget::Failure,
            Duration::ZERO,
            || {},
        );
        while let Some(at) = plan.tick(clock.elapsed()) {
            std::thread::sleep(at.saturating_sub(clock.elapsed()));
        }
    }

    /// Cuts the exit short if it hangs, on a driver that never answers for one.
    fn limit_exit(limit: Duration) -> Option<Watchdog> {
        Watchdog::start(
            || true,
            limit,
            move || {
                log::error!("closing took over {} s: ended", limit.as_secs());
                std::process::exit(EXIT_FAULT);
            },
        )
    }

    /// Drawing failed for `why`, with `fault` if it is one of its own and not what followed the one before. The tabs
    /// run on without it. Whether the renderer is started again (from `about_to_wait`), or was too often already.
    fn renderer_failed(&mut self, now: Duration, why: &'static str, fault: Option<Fault>) -> bool {
        if let Some(fault) = fault {
            self.trace.keep(fault);
        }
        self.device_lost = false;
        self.surface_lost = false;
        self.renderer_fault = None;
        self.first = FirstFrame::new();
        self.first_retry_at = None;
        self.misses.rearm();
        self.presented_tab = None;
        self.drop_renderer();
        if !self.revealed && !self.order.is_empty() {
            // It never drew a frame, though it could be started: the next try begins with another backend.
            self.order.rotate_left(1);
        }
        if let Some(id) = self.surfaces.preparing.take()
            && let Some(tab) = self.surfaces.get_mut(id)
            && tab.draw_failed()
        {
            // This tab fails on every renderer. It is no longer drawn, so it cannot use up the
            // tries and close all the others.
            self.rebuild = Rebuild::default();
            return self.rebuild.failed(now);
        }
        let again = self.rebuild.failed(now);
        if again {
            log::error!("drawing failed ({why}): starting it again");
            self.keyboard.root_notice(&[
                format!("Drawing failed ({why}) and is started again. The tabs kept running."),
                self.trace.words(),
            ]);
        }
        again
    }

    /// Why the window ends once the tries are used up.
    fn no_longer_drawn(&self, why: &str) -> String {
        let told = format!(
            "{APP_TITLE} can no longer draw its window: {why}. Starting the drawing again \
             did not help ({} tries), so the window and its tabs are closed. {}",
            Rebuild::TRIES,
            self.trace.words()
        );
        told.trim_end().into()
    }

    fn recover_drawing(
        &mut self,
        event_loop: &ActiveEventLoop,
        why: &'static str,
        fault: Option<Fault>,
    ) {
        if !self.renderer_failed(self.started.elapsed(), why, fault) {
            save_placement(&*self.store, self.tracker.get());
            let text = self.no_longer_drawn(why);
            self.fail(event_loop, EXIT_NO_RENDERER, &text);
        }
    }

    /// What went wrong with the renderer in a frame or since the last one, `panic` if the frame ended with one. An
    /// error of the graphics library comes first: the others can follow from it.
    fn drawing_fault(&mut self, panic: Option<Fault>) -> Option<(&'static str, Fault)> {
        if let Some(error) = self.graphics.as_ref().and_then(Errors::take) {
            let fault = Fault::from(error);
            return Some((fault.kind.words(), fault));
        }
        if let Some(fault) = panic {
            return Some(("an internal error while drawing", fault));
        }
        if let Some(fault) = self.renderer_fault.take() {
            return Some(("an internal error while the window changed", fault));
        }
        let lost = if self.device_lost {
            Fault::here(Kind::DeviceLost)
        } else if self.surface_lost {
            Fault::here(Kind::SurfaceLost)
        } else {
            return None;
        };
        Some((lost.kind.words(), lost))
    }

    /// Draws a frame. A panic there, an error of the graphics library or a lost device costs the renderer, not the
    /// tabs.
    fn draw_or_recover(&mut self, event_loop: &ActiveEventLoop) {
        let drawn = guarded(|| self.draw());
        self.recover_fault(event_loop, drawn.err());
    }

    /// Starts the renderer again if it failed, in a frame (`panic`) or outside of one ([`on_renderer`]).
    fn recover_fault(&mut self, event_loop: &ActiveEventLoop, panic: Option<Fault>) {
        if let Some((why, fault)) = self.drawing_fault(panic) {
            self.recover_drawing(event_loop, why, Some(fault));
        }
    }

    fn start_renderer(
        &mut self,
        event_loop: &ActiveEventLoop,
        window: &Arc<Window>,
    ) -> Result<Renderer, xiu_render::StartError> {
        let size = window.inner_size();
        let display = event_loop.owned_display_handle();
        // the system's fonts, read once, at the scale of the monitor the window opens on
        let mut glyphs = Box::new(system_glyphs(window.scale_factor()));
        self.surfaces.tabs.fonts = glyphs
            .font()
            .into_iter()
            .flat_map(|font| font.families())
            .map(str::to_ascii_lowercase)
            .collect();
        if let Some(font) = glyphs.font_mut() {
            font.prefetch_banner_faces();
        }
        let renderer = Renderer::start(
            window.clone(),
            || display.clone(),
            (size.width, size.height),
            &self.order,
            glyphs,
            window.scale_factor(),
        )?;
        self.graphics = Some(renderer.errors().clone());
        self.trace.backend = Some(renderer.backend());
        self.surfaces.row.drawn_by(renderer.card());
        Ok(renderer)
    }

    /// The window's second renderer, on a new device. The schemes, the bars and the grid are
    /// told to it as they were to the first.
    fn rebuild_renderer(&mut self, event_loop: &ActiveEventLoop) {
        let Some(window) = self.window.clone() else {
            return;
        };
        // the device can be lost again as soon as it is there
        let started = guarded(|| {
            self.start_renderer(event_loop, &window)
                .map(|mut renderer| {
                    renderer.set_schemes(crate::schemes::compiled());
                    renderer.scheme_refresh(self.refresh.seconds());
                    renderer.set_tab_bars(true);
                    if let Some(shell) = &self.shell {
                        renderer.set_row_at(shell.row_at());
                    }
                    renderer
                })
        });
        let renderer = match started {
            Ok(Ok(renderer)) => renderer,
            // Without a fault of its own: the trace keeps the one that this start was to mend.
            Ok(Err(_)) => {
                self.recover_drawing(event_loop, "no graphics device could be opened", None);
                return;
            }
            Err(fault) => {
                let why = "an internal error while the drawing was started";
                self.recover_drawing(event_loop, why, Some(fault));
                return;
            }
        };
        log::info!("drawing again with {}", renderer.backend());
        self.renderer = Some(renderer);
        self.motion.refresh = true;
        self.after(event_loop, Effect::Redraw);
    }

    /// The event loop ended by the panic `fault`: what the exits above do, with the loop gone. The
    /// words for the notice.
    fn crashed(&mut self, fault: Fault) -> String {
        log::error!("{APP_TITLE} failed: closing its tabs");
        let limit = Self::limit_exit(EXIT_LIMIT);
        self.trace.keep(fault);
        // What fails from here on follows from that.
        let _ = guarded(|| save_placement(&*self.store, self.tracker.get()));
        #[cfg(windows)]
        self.end_subclass.take();
        self.surfaces.access.leave();
        self.drop_renderer();
        let window = self.window.take();
        let _ = guarded(|| drop(window));
        self.close_sessions();
        let _ = guarded(commands::stop);
        drop(limit); // the notice waits for its reader
        self.exit_code = EXIT_FAULT;
        self.startup_error = None;
        format!(
            "{APP_TITLE} ended because of an error in it, and its tabs were closed. {}",
            self.trace.words()
        )
    }

    /// Makes the window off the screen (hidden, and cloaked on Windows), places it at its own
    /// monitor's DPI, maximises it if it was left so, starts the renderer at that size, and puts
    /// it on the screen only once a black frame was presented: nothing flashes white or jumps.
    /// It has no OS decorations: its controls are the symbols Xiu draws, and the window is
    /// no smaller than they and a stretch of the strip to move it by need.
    fn open(&mut self, event_loop: &ActiveEventLoop) {
        let (min_w, min_h) = controls::MIN_SIZE_PX;
        let attributes = Window::default_attributes()
            .with_title(APP_TITLE)
            .with_visible(false)
            .with_decorations(false)
            .with_min_inner_size(LogicalSize::new(min_w, min_h));
        #[cfg(target_os = "linux")]
        let attributes = os::linux::identify(attributes, self.backend);
        // An X window is made with alpha only when something kept asks for it; it cannot get it
        // later, and is told so then.
        #[cfg(target_os = "linux")]
        let attributes = if self.backend == Backend::X11 {
            let kept = self.store.load_opacity().ok().flatten();
            let profiles = self.profiles.load().map(|(profiles, _)| profiles);
            let alpha = see_through::asked_at_start(kept.as_deref(), profiles.as_ref());
            attributes.with_transparent(alpha)
        } else {
            attributes
        };
        let window = match event_loop.create_window(attributes) {
            Ok(w) => Arc::new(w),
            Err(e) => {
                self.fail(
                    event_loop,
                    EXIT_NO_WINDOW,
                    &format!("{APP_TITLE} cannot open its window: {e}"),
                );
                return;
            }
        };
        self.cloaked = os::set_cloaked(&window, true);
        os::window_icon::show(&window, window.scale_factor());
        monitors::log_dpi_awareness();

        let (outer, inner) = (window.outer_size(), window.inner_size());
        let measured = Frame {
            w: outer.width.saturating_sub(inner.width),
            h: outer.height.saturating_sub(inner.height),
        };
        let measured_at = window.scale_factor();
        // undecorated, the window is all client area at every DPI (winit takes the frame's styles'
        // room back in WM_NCCALCSIZE, though the styles stay for snapping and the taskbar)
        let decorated = window.is_decorated();
        let frame_for = |scale: f64| {
            if !decorated {
                return Frame::default();
            }
            os::frame_at(&window, scale)
                .unwrap_or_else(|| scale_frame(measured, measured_at, scale))
        };
        let works = monitors::work_areas(event_loop);
        let opening_on = window
            .current_monitor()
            .and_then(|m| monitors::work_area(&m));
        let kept = match self.store.load() {
            Ok(kept) => kept,
            Err(e) => {
                log::warn!("the kept window place could not be read: {e}");
                None
            }
        };
        #[cfg(not(target_os = "linux"))]
        let place = opening_place(kept, &works, opening_on, frame_for);
        #[cfg(target_os = "linux")]
        let place = {
            let desktop = if self.backend == Backend::X11 {
                os::linux::x11_work_area(&window)
            } else {
                None
            };
            let clip = |w| desktop.as_ref().map_or(w, |areas| areas.clip(w));
            let areas: Vec<_> = works.iter().copied().map(clip).collect();
            self.backend
                .opening(kept, &areas, opening_on.map(clip), measured_at)
        };
        log::info!(
            "monitors {works:?}; frame {measured:?} measured at scale {measured_at}, {:?} computed; \
             kept {kept:?}, opening at {place:?}",
            frame_for(measured_at)
        );
        if let Some(p) = place {
            #[cfg(not(target_os = "linux"))]
            window.set_outer_position(PhysicalPosition::new(p.x, p.y));
            #[cfg(target_os = "linux")]
            if let Some((x, y)) = self.backend.position(p) {
                window.set_outer_position(PhysicalPosition::new(x, y));
            }
            let _ = window.request_inner_size(PhysicalSize::new(p.w, p.h));
        }
        // where the window is on the screen, for a double click on its strip; each Moved after
        if let Ok(at) = window.outer_position() {
            let _ = self.pointer.window_at(f64::from(at.x), f64::from(at.y));
        }
        self.tracker.set(PlaceTracker::new(place));
        #[cfg(windows)]
        {
            let sessions = self.surfaces.sessions.clone();
            let store = self.store.clone();
            let tracker = self.tracker.clone();
            let wakes = self.events.clone();
            let complete = self.end_complete.clone();
            let started = Cell::new(false);
            match os::EndSubclass::install(&window, self.visuals.clone(), move || {
                if started.replace(true) {
                    return;
                }
                let clock = Instant::now();
                let mut plan = Shutdown::start(&sessions, Budget::Windows, Duration::ZERO, || {
                    save_placement(&*store, tracker.get());
                });
                while let Some(at) = plan.tick(clock.elapsed()) {
                    std::thread::sleep(at.saturating_sub(clock.elapsed()));
                }
                complete.store(true, std::sync::atomic::Ordering::Release);
                wakes.send(UserEvent::EndSession);
            }) {
                Ok(hook) => self.end_subclass = Some(hook),
                Err(_) => log::warn!("end-session: window hook unavailable"),
            }
            self.answer_uia(&window);
        }
        #[cfg(target_os = "linux")]
        self.answer_atspi(&window);
        let maximised = place.is_some_and(|p| p.maximised);
        #[cfg(not(target_os = "linux"))]
        let plan = RevealPlan::new(maximised, self.cloaked);
        #[cfg(target_os = "linux")]
        let plan = self.backend.reveal_plan(maximised);
        self.plan = plan;
        if self.plan.show_cloaked_before_first_frame {
            window.set_visible(true);
        }
        if self.plan.maximise_before_first_frame {
            window.set_maximized(true);
        }

        let size = window.inner_size();
        match self.start_renderer(event_loop, &window) {
            Ok(mut renderer) => {
                change_title(
                    &mut self.last_title,
                    window_title(Some((renderer.backend(), renderer.adapter_name()))),
                    |title| window.set_title(title),
                );
                let mut shell = commands::native_shell(ShellInfo {
                    version: xiu_command::VERSION.to_string(),
                    renderer: renderer.backend().to_string(),
                    adapter: renderer.adapter_name().to_string(),
                    account: account::os_account(),
                });
                shell.set_animation(self.animation);
                let schemes = crate::schemes::compiled();
                if let Some(notice) =
                    crate::schemes::start(&mut shell, &schemes.registry, self.store.as_ref())
                {
                    self.keyboard.root_notice(&[notice.into()]);
                }
                let kept = self.store.load_row().unwrap_or_else(|e| {
                    log::warn!("cannot read the setting of the row of tabs: {e}");
                    None
                });
                shell.set_row(&row::names(), &row::COLOURS.map(|c| c.0), kept.as_deref());
                shell.set_row_at(self.store.load_tabs().map_or_else(
                    |e| {
                        log::warn!("cannot read the place of the row of tabs: {e}");
                        controls::RowAt::default()
                    },
                    Option::unwrap_or_default,
                ));
                shell.set_right_click(self.store.load_right_click().map_or_else(
                    |e| {
                        log::warn!("cannot read whose a right click is: {e}");
                        controls::RightClick::default()
                    },
                    Option::unwrap_or_default,
                ));
                shell.set_new_tabs(self.store.load_new_tabs().map_or_else(
                    |e| {
                        log::warn!("cannot read what a new tab opens: {e}");
                        controls::NewTabs::default()
                    },
                    Option::unwrap_or_default,
                ));
                shell.set_asks_to_quit(self.store.load_ask_quit().map_or_else(
                    |e| {
                        log::warn!("cannot read whether to ask before quitting: {e}");
                        false
                    },
                    Option::unwrap_or_default,
                ));
                if cfg!(feature = "page") {
                    let sites = self.store.load_sites().unwrap_or_else(|e| {
                        log::warn!("cannot read the sites that Xiu shows itself: {e}");
                        None
                    });
                    shell.restore_sites(sites.as_deref());
                }
                let recent = self.store.load_recent().unwrap_or_else(|e| {
                    log::warn!("cannot read the last sessions: {e}");
                    None
                });
                shell.restore_recents(recent.as_deref());
                renderer.set_schemes(schemes);
                renderer.set_tab_bars(true);
                renderer.set_row_at(shell.row_at());
                self.shell = Some(shell);
                self.restore_opacity();
                self.restore_profiles();
                self.start_text();
                self.restore_frames();
                log::info!(
                    "the first frame at {}x{} (maximised {})",
                    size.width,
                    size.height,
                    os::is_maximised(&window)
                );
                self.renderer = Some(renderer);
            }
            Err(e) => {
                drop(window);
                self.fail(
                    event_loop,
                    EXIT_NO_RENDERER,
                    &no_renderer_message(&e.failures),
                );
                return;
            }
        }
        self.pointer.set_scale(window.scale_factor());
        let inner = window.inner_size();
        self.pointer.set_size((inner.width, inner.height));
        self.pointer.set_restore(os::is_maximised(&window));
        self.start_html();
        self.focused = window.has_focus();
        self.window = Some(window);
        self.tell_refresh();
        self.try_first_frame(event_loop);
    }

    /// Root's grid and scheme follow every frame, even while its editor is in the background.
    fn size_root(&mut self) {
        let (Some(renderer), Some(shell)) = (&mut self.renderer, &mut self.shell) else {
            return;
        };
        let (cols, rows) = renderer.grid();
        shell.resize(cols, rows);
        let name = self.surfaces.scheme(shell).unwrap_or("none");
        renderer.set_scheme(name);
    }

    fn motion_allowed(&self, preferences: os::VisualPreferences) -> bool {
        !preferences.reduced_motion && self.shell.as_ref().map_or(self.animation, Shell::animation)
    }

    /// The animation's time now, in seconds, while motion is allowed and a scheme is selected.
    fn animation_time(&self, preferences: os::VisualPreferences) -> Option<f64> {
        let has_scheme = self
            .shell
            .as_ref()
            .is_some_and(|s| self.surfaces.scheme(s).is_some());
        crate::schemes::animation_time(
            self.started.elapsed().as_secs_f64(),
            has_scheme && !self.occluded,
            self.keyboard.page.in_preferences(),
            self.shell.as_ref().map_or(self.animation, Shell::animation),
            preferences.reduced_motion,
        )
    }

    /// Tells the input method where text goes, so its candidates open beside it: the caret of
    /// the search field or the address prompt while one is open, else the cursor.
    fn place_ime(&self, cursor: Option<xiu_core::shell::Cursor>) {
        let (Some(window), Some(renderer)) = (&self.window, &self.renderer) else {
            return;
        };
        if let Some((position, size)) = scene_input::ime_area(
            self.html_caret().or(renderer.field_caret()),
            renderer.last_presented(),
            cursor,
        ) {
            window.set_ime_cursor_area(position, size);
        }
    }

    /// What the window opens with: its row of tabs, and in front the first of them, on which one picks its session.
    /// The shell's text is there only where the settings ask for it, or where profiles are to open with the window.
    /// The console starts when text is first shown.
    fn start_text(&mut self) {
        let kept = |name: &str, value: std::io::Result<Option<bool>>| {
            value.unwrap_or_else(|e| {
                log::warn!("cannot read the setting `{name}`: {e}");
                None
            })
        };
        let wanted = kept("shell", self.store.load_shell()).unwrap_or(false);
        self.surfaces.tip = kept("tip", self.store.load_tip()).unwrap_or(true);
        self.surfaces.front = Front::Tab;
        if let Some(shell) = &mut self.shell {
            // The page that the start named is tab 1, whatever the settings open.
            let page = self.html.is_asked();
            let wanted = wanted && !page;
            let asked = !page && !shell.profiles().startup().is_empty();
            let picks = cfg!(feature = "page");
            self.surfaces.picks = picks;
            let default = shell.new_tabs() == controls::NewTabs::Default;
            self.surfaces.default_first = picks && default && !asked && !page;
            shell.set_overlay(wanted || asked || self.surfaces.default_first);
            let none = self.surfaces.tabs.order.is_empty();
            if picks && none && !asked && !self.surfaces.default_first {
                let id = self.surfaces.tabs.push_picker();
                if wanted {
                    self.surfaces.tabs.stay_on(CONSOLE);
                    self.surfaces.before = Some(id);
                }
            }
        }
    }

    /// Something in the row was chosen, by hand or by a command: the text is shown with it.
    fn show_text(&mut self) {
        if let Some(shell) = self.shell.as_mut().filter(|shell| !shell.overlay()) {
            shell.set_overlay(true);
            log::info!("the overlay is shown");
            self.end_tip();
        }
    }

    /// The text was brought up by hand once, so nobody needs to be told how.
    fn end_tip(&mut self) {
        if std::mem::take(&mut self.surfaces.tip)
            && let Err(e) = self.store.end_tip()
        {
            log::warn!("cannot keep that the tip was followed: {e}");
        }
    }

    /// Shows or hides the shell's text (the circle, its shortcut; the `overlay` command does it
    /// in the shell).
    fn toggle_overlay(&mut self, event_loop: &ActiveEventLoop) {
        if let Some(effect) = self.switch_overlay() {
            self.after(event_loop, effect);
        }
    }

    /// The switch itself. With the keyboard's page open it is not played as a tube television's:
    /// the page was in the window, not the text, and the page goes at once. From a tab with a page it brings up the
    /// console, and puts that away again.
    fn switch_overlay(&mut self) -> Option<Effect> {
        let page = self.keyboard.page.active();
        self.keyboard.dismiss();
        let over_page = self.surfaces.paged().is_some();
        if over_page {
            self.switch_to(CONSOLE);
        }
        if over_page || self.put_away() {
            if page {
                self.end_tube();
            }
            return Some(Effect::Redraw);
        }
        let shell = self.shell.as_mut()?;
        let effect = shell.toggle_overlay();
        let shown = shell.overlay();
        log::info!("the overlay is {}", if shown { "shown" } else { "hidden" });
        if shown {
            self.end_tip();
        }
        if page {
            self.end_tube();
        }
        Some(effect)
    }

    /// The input method follows the shell's text: off while it is hidden, so nothing is composed
    /// for a shell that takes nothing (however it was hidden: the circle, its shortcut, the
    /// `overlay` command). The row of tabs does not follow it: the line of an address stays open, and has the input
    /// method.
    fn follow_overlay(&mut self) {
        self.settle_focus();
        self.sync_html();
        self.note_news();
        let now = self.started.elapsed().as_millis() as u64;
        let (layout, exclusive, _) = self.key_state(now);
        if self.surfaces.owner().is_some() && self.pointer.focus.current().is_none() {
            self.surfaces.address = None;
        }
        let covered = self.surfaces.owner().is_some() || self.keyboard.page.active();
        if covered || !self.shown() {
            self.cancel_pointer();
        }
        if covered {
            self.widget_pointer.over_block(None, now);
        }
        let shown = self.ime_enabled(layout, exclusive);
        if !shown {
            self.cancel_composition();
        }
        if let Some(window) = &self.window
            && let Some(allowed) = self.ime.now(shown)
        {
            window.set_ime_allowed(allowed);
        }
    }

    fn ime_enabled(&self, layout: xiu_term::layout::Layout, exclusive: bool) -> bool {
        self.surfaces.owner().is_none()
            && (self.pointer.focus.current().is_none() || self.keyboard.page.active())
            && if self.keyboard.page.editing() {
                self.focused
            } else if self.html_ready() {
                self.html_composes()
            } else {
                (self.shown() || self.surfaces.address.is_some())
                    && (!self.tab_visible() || self.focused)
                    && !exclusive
                    && layout == xiu_term::layout::Layout::System
            }
    }

    fn shown(&self) -> bool {
        self.shell.as_ref().is_some_and(Shell::overlay)
    }

    /// What the window's first line says of what is in front: the title of a page that is seen, else of the tab, the
    /// console or Root, whose text may be hidden. Control characters, and what reorders text, are left out.
    fn front_title(&self) -> String {
        let page = self.surfaces.page_name.as_deref();
        let title = match page.filter(|_| self.html_visible()) {
            Some(page) => page.to_owned(),
            None => match self.surfaces.tabs.current() {
                Some(slot) if self.surfaces.front == Front::Tab => slot.front_title().to_owned(),
                _ => commands::root_title().unwrap_or_else(|| "Commands of Xiu".into()),
            },
        };
        xiu_term::clean_title(&title).trim().to_owned()
    }

    /// What a frame shows of the window's own.
    fn front(&self) -> widget_input::Look {
        let shown = self.shown();
        widget_input::Look {
            shown,
            focus: self.pointer.focus,
            title: self.front_title(),
            tip: self.tip(),
        }
    }

    /// How the text is brought up, until that was done once. Not over a page, which it would cover.
    fn tip(&self) -> Option<&'static str> {
        (self.surfaces.tip && !self.shown() && !self.html_visible())
            .then_some("λ or Ctrl+Shift+` shows the shell")
    }

    /// What a page leaves free of the window at its top and at its bottom.
    #[cfg(feature = "page")]
    fn page_room(&self) -> (u32, u32) {
        match &self.renderer {
            Some(renderer) => renderer.page_room(),
            // While it is made anew the row is where the last frame had it.
            None => {
                let layout = self.pointer.layout();
                let title = xiu_core::grid::margins(layout.scale).top;
                match self.widget_pointer.bars.strip() {
                    Some(row) if row.y + row.height < layout.size.1 => (row.y + row.height, 0),
                    Some(row) => (title, row.height),
                    None => (title, 0),
                }
            }
        }
    }

    fn tab_visible(&self) -> bool {
        self.surfaces.front == Front::Tab && self.shown() && !self.keyboard.page.active()
    }

    fn size(&self) -> Option<io::GridSize> {
        let r = self.renderer.as_ref()?;
        let window = self.window.as_ref()?;
        let size = window.inner_size();
        if !should_draw(
            (size.width, size.height),
            window.is_minimized().unwrap_or(false),
        ) {
            return None;
        }
        let cell = r.cell();
        let margins =
            TermExtras::margins(r.margins(), cell, r.size().0, self.surfaces.times.is_some());
        Some(io::GridSize {
            size: io::grid_size(r.size(), cell, margins),
            cell,
        })
    }

    fn resize_tab(&mut self, size: Option<io::GridSize>) {
        if let Some(size) = size {
            let now = self.started.elapsed().as_millis() as u64;
            for tab in self
                .surfaces
                .tabs
                .slots_mut()
                .filter_map(|s| s.pty.as_mut())
            {
                tab.resize(now, size);
            }
        }
    }

    /// Change the font before focus or program input can flush a stale PTY size.
    /// A view switch with identical settings does no font or grid work.
    fn sync_console(&mut self) {
        if let Some(shell) = &mut self.shell
            && let Some(notice) =
                crate::schemes::save(shell, self.store.as_ref(), &mut self.scheme_write_warned)
        {
            self.keyboard.root_notice(&[notice.into()]);
        }
        self.keep_frames();
        self.keep_row();
        self.keep_opacity();
        self.keep_profiles();
        let Some(renderer) = &mut self.renderer else {
            return;
        };
        let default = Console::default();
        let console = self.surfaces.console().unwrap_or(&default);
        let mut changed = false;
        on_renderer(renderer, &mut self.renderer_fault, |renderer| {
            let moved = self
                .shell
                .as_ref()
                .is_some_and(|shell| renderer.set_row_at(shell.row_at()));
            changed = renderer.set_console(console) || moved;
        });
        if changed {
            self.reflow(self.size());
        }
    }

    /// Forget captures in the old coordinate system. Only a successful frame
    /// can supply a replacement hit grid and IME cursor area.
    fn reflow(&mut self, size: Option<io::GridSize>) {
        self.presented_tab = None;
        self.bar_press = None;
        self.close_tab_menu();
        self.cancel_pointer();
        self.motion.refresh = true;
        self.resize_tab(size);
        self.size_root();
    }

    fn sync_surfaces(&mut self) {
        if !self.keyboard.page.active() {
            // One step back from the settings shows the menu they were opened from. Closed
            // another way, by a click beside them or with the text, that menu is gone too.
            let back = self.keyboard.page.take_step_back();
            if let Some(parent) = self.surfaces.preferences_parent.take()
                && back
                && self.surfaces.owner().is_none()
            {
                self.surfaces.menu = Some(parent);
                self.widget_pointer.layout = None;
            }
        }
        if self.shown() && self.surfaces.paged().is_some() {
            // A command shows the text, and a tab with a page has none.
            self.select_id(CONSOLE);
        }
        if !self.surfaces.attempted && self.size().is_some() {
            self.startup(&tabs::Launchers::native());
        }
        self.keep_picker();
        self.reveal_close_notice();
        self.ask_program();
        self.sync_console();
        self.transfer_owner();
        self.update_title();
        self.follow_overlay();
    }

    fn reveal_close_notice(&mut self) -> bool {
        let told = self.surfaces.tabs.slots_mut().find_map(|s| {
            s.pty
                .as_mut()
                .is_some_and(Tab::take_close_notice)
                .then_some(s.id)
        });
        if let Some(id) = told {
            self.select_id(id);
        }
        told.is_some()
    }

    fn transfer_owner(&mut self) {
        let active = self.tab_visible();
        self.surfaces
            .blink
            .retain_tab(active.then(|| self.surfaces.active_id()));
        self.surfaces
            .access
            .retain_focus((self.focused && active).then(|| self.surfaces.active_id()));
        if !active && self.pointer.focus.current().is_none() {
            self.surfaces.find = None;
        }
        if let Some(tab) = self.surfaces.tabs.as_ref()
            && tab.state.with(|s| {
                let changed = self.keyboard.transfer_session(
                    &mut s.term,
                    active,
                    self.surfaces.tabs.profiled(),
                );
                if changed {
                    s.term.discard_pending_clipboard();
                }
                changed
            })
        {
            self.cancel_pointer();
            self.cancel_composition();
        }
    }

    fn cancel_composition(&mut self) {
        self.keyboard.page.preedit.clear();
        if let Some(address) = &mut self.surfaces.address {
            address.clear_preedit();
        }
        if let Some(find) = &mut self.surfaces.find {
            find.clear_preedit();
        }
        if let Some(tab) = self.surfaces.tabs.as_mut() {
            tab.preedit = None;
        }
        if std::mem::take(&mut self.composing) {
            self.discard_ime_commit = true;
            self.cancelled = Some(std::mem::take(&mut self.composed));
            if let Some(shell) = &mut self.shell {
                shell.set_preedit("");
            }
            self.html_stops_composing();
            if let Some(window) = &self.window
                && self.ime.now(false).is_some()
            {
                window.set_ime_allowed(false);
            }
        }
    }

    fn key_state(&mut self, now: u64) -> (xiu_term::layout::Layout, bool, bool) {
        if self.tab_visible()
            && let Some(tab) = self.surfaces.tabs.as_ref()
        {
            return tab.state.with(|s| {
                (
                    s.term.keyboard_layout(now),
                    s.term.keyboard_activity(now) != Activity::Idle,
                    s.term.alt_screen(),
                )
            });
        }
        (
            self.keyboard.layout(now),
            self.keyboard.exclusive(now),
            false,
        )
    }

    fn update_title(&mut self) {
        let (Some(window), Some(renderer)) = (&self.window, &self.renderer) else {
            return;
        };
        let title = self.page_title().unwrap_or_else(|| {
            match (self.surfaces.front, self.surfaces.tabs.current()) {
                (Front::Tab, Some(slot)) => tab_window_title(Some(slot.title()), ""),
                _ => window_title(Some((renderer.backend(), renderer.adapter_name()))),
            }
        });
        change_title(&mut self.last_title, title, |title| window.set_title(title));
    }

    fn tell_in_root(&mut self, lines: &[String]) {
        self.select_id(ROOT);
        self.keyboard.dismiss();
        if let Some(shell) = &mut self.shell {
            shell.scroll_by(-(shell.scrolled() as isize));
        }
        self.keyboard.root_notice(lines);
        self.update_title();
        self.follow_overlay();
        if self.shown()
            && let Some(window) = &self.window
        {
            window.request_redraw();
        }
    }

    /// Acts on what the pointer did to the symbols, the top strip or the border: the cursor, a
    /// frame when the chrome looks different, and the action: the circle's, or the triangle's, the
    /// square's and the X's (minimise, maximise or restore, close).
    fn act(&mut self, event_loop: &ActiveEventLoop, outcome: Outcome) {
        let Some(window) = self.window.clone() else {
            return;
        };
        self.update_pointer_icon();
        if outcome.redraw {
            self.misses.rearm();
            window.request_redraw();
        }
        let Some(action) = outcome.action else {
            return;
        };
        log::debug!("pointer action {action:?}");
        match action {
            Action::ToggleOverlay => self.toggle_overlay(event_loop),
            Action::Menu => {
                self.open_menu();
                self.follow_overlay();
                window.request_redraw();
            }
            Action::Minimise => {
                log::info!("minimising");
                if let Some(renderer) = &mut self.renderer {
                    renderer.pause_scheme();
                }
                window.set_minimized(true);
            }
            Action::MaximiseRestore => {
                let maximised = os::is_maximised(&window);
                log::info!("{}", if maximised { "restoring" } else { "maximising" });
                window.set_maximized(!maximised);
            }
            Action::Close => {
                log::info!("the X: closing");
                self.close(event_loop);
            }
            Action::Drag => {
                if let Err(e) = window.drag_window() {
                    log::warn!("the window cannot be moved: {e}");
                }
            }
            Action::Resize(edge) => {
                if let Err(e) = window.drag_resize_window(direction(edge)) {
                    log::warn!("the window cannot be resized: {e}");
                }
            }
        }
    }

    /// Acts on what a key, the input method or the wheel did to the shell.
    fn after(&mut self, event_loop: &ActiveEventLoop, effect: Effect) {
        match effect {
            Effect::None => {}
            Effect::Redraw => {
                self.sync_surfaces();
                if let Some(window) = &self.window {
                    self.misses.rearm();
                    window.request_redraw();
                }
            }
            Effect::Exit => {
                log::info!("exit entered at the prompt: closing");
                self.close(event_loop);
            }
        }
    }

    /// Opens what was chosen on the page of a new tab, before the next key can go elsewhere.
    fn act_on_page(&mut self, event_loop: &ActiveEventLoop) {
        if self.open_chosen(&tabs::Launchers::native()) {
            self.after(event_loop, Effect::Redraw);
        }
    }

    /// The first frame. What fails there costs the renderer, as it does in every later one.
    fn try_first_frame(&mut self, event_loop: &ActiveEventLoop) {
        let drawn = guarded(|| self.first_frame(event_loop));
        self.recover_fault(event_loop, drawn.err());
    }

    /// Draws the first frame while the window is off the screen; puts it on the screen once that
    /// frame was presented, else tries again shortly (or, after too many, says so and ends).
    fn first_frame(&mut self, event_loop: &ActiveEventLoop) {
        if self.size().is_none() {
            self.first_retry_at = None;
            event_loop.set_control_flow(ControlFlow::Wait);
            return;
        }
        self.size_root();
        self.set_ground();
        let Some(shell) = &self.shell else { return };
        let view = self
            .keyboard
            .view(shell, self.started.elapsed().as_millis() as u64);
        let visuals = self.frame_visuals(0);
        let pose = self.scene_pose();
        let (Some(window), Some(renderer)) = (&self.window, &mut self.renderer) else {
            return;
        };
        let overlay = self.shell.as_ref().is_none_or(Shell::overlay);
        renderer.set_high_contrast(visuals.high_contrast);
        renderer.set_scene(pose, true);
        let outcome = renderer.render(&view, None, self.pointer.chrome(overlay));
        self.device_lost = renderer.lost();
        if self.device_lost || renderer.errors().any() {
            // Not a frame to show the window with: the renderer is started again.
            return;
        }
        match self.first.after(outcome) {
            FirstStep::Reveal => {
                let size = window.inner_size();
                log::info!(
                    "the first black frame is presented at {}x{}: showing the window",
                    size.width,
                    size.height
                );
                if let Some(began) = STARTED.get() {
                    // from run()'s start to the first frame shown
                    log::info!(
                        "{}",
                        xiu_core::timed::words("startup to the first frame", began.elapsed())
                    );
                }
                #[cfg(not(target_os = "linux"))]
                if !self.plan.show_cloaked_before_first_frame {
                    window.set_visible(true);
                }
                #[cfg(target_os = "linux")]
                if self.backend.map_after_present() {
                    window.set_visible(true);
                    if self.plan.maximise_after_map {
                        window.set_maximized(true);
                    }
                    window.request_redraw();
                }
                if self.cloaked {
                    self.cloaked = !os::set_cloaked(window, false);
                }
                let plays = self.plays_tube();
                if let Some(renderer) = self.renderer.as_mut().filter(|_| plays) {
                    renderer.make_tube_ready();
                }
                self.revealed = true;
                event_loop.set_control_flow(ControlFlow::Wait);
                // Present the startup tabs once, even with animation disabled.
                window.request_redraw();
                self.tell_refresh();
                self.sync_surfaces();
            }
            FirstStep::TryAgain => {
                log::debug!("the first frame was not presented ({outcome:?}): trying again");
                let at = Instant::now() + FIRST_FRAME_RETRY;
                self.first_retry_at = Some(at);
                event_loop.set_control_flow(ControlFlow::WaitUntil(at));
            }
            FirstStep::GiveUp => {
                self.trace.keep(Fault::here(Kind::NotPresented));
                let text = format!(
                    "{APP_TITLE} could not draw its first frame ({FIRST_FRAME_TRIES} tries, each \
                     asking the surface up to {ATTEMPTS} times). {}",
                    self.trace.words()
                );
                self.fail(event_loop, EXIT_NO_RENDERER, &text);
            }
        }
    }

    /// Draws a frame now, unless the window is minimised or has no size; asks for another when
    /// it was not presented.
    fn draw(&mut self) {
        let _frame = xiu_perf::span("frame.draw");
        let begins = self.frame_begins();
        let (Some(window), Some(renderer)) = (&self.window, &mut self.renderer) else {
            return;
        };
        let size = window.inner_size();
        let minimised = window.is_minimized().unwrap_or(false);
        if !crate::schemes::window_exposed(
            (size.width, size.height),
            window.is_visible(),
            minimised,
            self.occluded,
        ) {
            renderer.pause_scheme();
            self.end_tube();
            log::trace!("not drawn: hidden, minimised or without a size");
            return;
        }
        renderer.resize((size.width, size.height));
        self.resize_tab(self.size());
        self.size_root();
        self.follow_overlay();
        self.set_blink_interval(self.visuals.visual_preferences());
        let now = self.started.elapsed().as_millis() as u64;
        let visuals = self.frame_visuals(now);
        let tube = self.tube_level(now);
        self.set_ground();
        self.settle_switch();
        let mut animation = visuals.animation;
        let chrome = self
            .pointer
            .chrome(self.shell.as_ref().is_none_or(Shell::overlay));
        let shown = self.shown();
        // The row of tabs is the window's: it is there whether the text is or not.
        let look = self.front();
        let flash_at = visuals.flash_at;
        let pose = self.scene_pose();
        let drop_hover = self
            .file_drop
            .hover_for(self.drop_target().map(|tab| tab.id));
        let renderer = self.renderer.as_mut().unwrap();
        renderer.set_high_contrast(visuals.high_contrast);
        renderer.set_row_look(self.surfaces.row.look());
        renderer.time_frame(begins);
        renderer.set_scene(pose, self.motion.refresh);
        renderer.set_tube(tube);
        if renderer.errors().any() {
            return; // an error from before the tab is prepared is not the tab's
        }
        let mut read = None;
        // Under the panel of settings the tab is drawn and goes on living, without the keys.
        let frame = self.surfaces.frame(
            shown && !self.keyboard.page.covers(),
            self.focused && !self.keyboard.page.active(),
            now,
            renderer,
            |renderer, term, look, extras| {
                let view = PresentedTab::new(look.identity, term, extras);
                (
                    without_error(
                        &renderer.errors().clone(),
                        renderer.prepare_term(term, look, extras),
                    ),
                    view.cursor(term, extras),
                    view,
                    crate::schemes::tab_covers_scheme(term),
                )
            },
            |renderer, (prepared, cursor, view, covers_scheme), surfaces| {
                animation = animation.filter(|_| !covers_scheme);
                let outcome = surfaces.draw_chrome(
                    renderer,
                    &mut self.widget_pointer,
                    flash_at,
                    &look,
                    drop_hover.or(self.motion.hover.as_deref()),
                    |renderer, widgets| match &self.shell {
                        Some(shell) if self.keyboard.page.floats() && widgets.menu.is_none() => {
                            self.keyboard.render_floating(
                                shell,
                                renderer,
                                surfaces.preferences_parent.as_ref(),
                                now,
                                widgets,
                                |renderer, widgets| {
                                    renderer.present_prepared(prepared, animation, chrome, widgets)
                                },
                            )
                        }
                        _ => renderer.present_prepared(prepared, animation, chrome, widgets),
                    },
                );
                (cursor, outcome, view)
            },
        );
        let (outcome, cursor, tab_view) = match frame {
            FrameInput::Root => {
                let Some(shell) = &self.shell else { return };
                let fading = self.surfaces.fading;
                if !shown && !fading {
                    // Nothing of the text is drawn, so no switch of it either (one that a tab
                    // holding its picture back has just cut short).
                    renderer.set_tube(None);
                }
                let page = self.keyboard.page.covers();
                let view = if (shown || fading) && self.surfaces.front == Front::Tab && !page {
                    // A failed-session notice needs the same opaque ground as the chrome.
                    animation = None;
                    self.surfaces.drawn_slot().unwrap().notice()
                } else if let Some(last) = self.surfaces.root_fading() {
                    last
                } else {
                    self.keyboard.view(shell, now)
                };
                let outcome = self.surfaces.draw_chrome(
                    renderer,
                    &mut self.widget_pointer,
                    flash_at,
                    &look,
                    None,
                    |renderer, widgets| {
                        if self.keyboard.page.floats() && widgets.menu.is_none() {
                            self.keyboard.render_floating(
                                shell,
                                renderer,
                                self.surfaces.preferences_parent.as_ref(),
                                now,
                                widgets,
                                |renderer, widgets| {
                                    renderer.render_with_widgets(&view, animation, chrome, widgets)
                                },
                            )
                        } else {
                            renderer.render_with_widgets(&view, animation, chrome, widgets)
                        }
                    },
                );
                read = self.surfaces.access.connected().then(|| view.clone());
                if fading && read.is_some() {
                    // A reader is told what the hidden root shows, not the text going off.
                    read = Some(self.keyboard.view(shell, now));
                }
                let drawn = (outcome, view.cursor, None);
                self.surfaces.root_drawn(view, shown && !page);
                drawn
            }
            FrameInput::Tab((cursor, outcome, view)) => (outcome, cursor, Some(view)),
            FrameInput::Hold => {
                renderer.pause_scheme();
                return;
            }
        };
        self.device_lost = renderer.lost();
        let animating = animation.is_some() && renderer.scheme_active();
        let notices = renderer.take_scheme_notices();
        self.frame_ends(outcome);
        self.sync_html();
        if !notices.is_empty() {
            self.keyboard.root_notice(&notices);
            if let Some(window) = &self.window {
                window.request_redraw();
            }
        }
        if outcome == FrameOutcome::Presented {
            self.place_ime(cursor);
        }
        if self.refresh.after_frame() {
            self.ask_refresh();
        }
        self.scene_frame_done(outcome, tab_view);
        if outcome == FrameOutcome::Presented {
            self.tube_shown(self.started.elapsed().as_millis() as u64);
            self.program_shown(now);
        }
        if outcome == FrameOutcome::Presented && self.surfaces.access.connected() {
            self.publish_access(read, now);
        }
        let Some(window) = &self.window else { return };
        match self.misses.after(outcome) {
            Next::Nothing => {
                // the animation's next frame: presenting waits for the display (vsync)
                let presented = outcome == FrameOutcome::Presented;
                let switching = self.tube.is_some_and(|tube| tube.moving());
                if keeps_drawing(animating || switching, presented, !self.occluded) {
                    window.request_redraw();
                }
            }
            Next::Redraw => window.request_redraw(),
            Next::WaitUntilVisible => {
                if let Some(renderer) = &mut self.renderer {
                    renderer.pause_scheme();
                }
                self.end_tube();
                log::debug!("the window cannot be seen: drawn when it can");
            }
            // draw_or_recover starts a new renderer
            Next::Renew => self.surface_lost = true,
            Next::GiveUp => {
                if self.misses.in_a_row() == MAX_MISSES_IN_A_ROW + 1 {
                    log::warn!(
                        "{MAX_MISSES_IN_A_ROW} frames in a row were not presented: no more \
                         redraws asked until the window changes"
                    );
                }
            }
        }
    }

    /// Notes the window as it is now, for the place to keep.
    fn observe(&mut self) {
        let Some(window) = &self.window else { return };
        #[cfg(target_os = "linux")]
        let position = if self.backend == Backend::Wayland {
            Ok(PhysicalPosition::new(0, 0))
        } else {
            window.outer_position()
        };
        #[cfg(not(target_os = "linux"))]
        let position = window.outer_position();
        let Ok(pos) = position else {
            return;
        };
        let size = window.inner_size();
        let mut tracker = self.tracker.get();
        tracker.observe(Observed {
            position: (pos.x, pos.y),
            size: (size.width, size.height),
            minimised: window.is_minimized().unwrap_or(false),
            maximised: os::is_maximised(window),
            scale: window.scale_factor(),
        });
        self.tracker.set(tracker);
    }

    fn close(&mut self, event_loop: &ActiveEventLoop) {
        self.ask_close(event_loop, CloseTarget::Window);
    }

    fn ask_close(&mut self, event_loop: &ActiveEventLoop, target: CloseTarget) {
        if self.quits(target) {
            self.quit(event_loop);
        } else if self.request_next_close(target) {
            self.finish_close(event_loop);
        } else {
            self.after(event_loop, Effect::Redraw);
        }
    }

    /// Whether this close ends the window without a question about what the tabs run. The tabs have their Ctrl+C then,
    /// and `shutdown` closes each of them as soon as nothing runs there, or when their time is over.
    fn quits(&mut self, target: CloseTarget) -> bool {
        if target != CloseTarget::Window || self.shell.as_ref().is_some_and(Shell::asks_to_quit) {
            return false;
        }
        // What was changed last is kept before the window goes.
        self.sync_console();
        self.shutdown = Some(Shutdown::start(
            &self.surfaces.sessions,
            Budget::Windows,
            self.started.elapsed(),
            || save_placement(&*self.store, self.tracker.get()),
        ));
        true
    }

    /// The window goes at once. The event loop goes on until the tabs have ended (`about_to_wait`).
    fn quit(&mut self, event_loop: &ActiveEventLoop) {
        if let Some(window) = &self.window {
            window.set_visible(false);
        }
        // The plan's own limit is only looked at between two questions to a tab, and one may never be answered.
        self.closing = Self::limit_exit(QUIT_LIMIT);
        // Nobody can give this window a command any more, also not while its tabs end.
        commands::stop();
        // The hidden window still hears that Windows signs out, and then holds it up until the tabs have ended.
        // A page must not play on in it.
        #[cfg(windows)]
        self.end_html();
        // Wayland cannot hide a window: only without one it is gone.
        #[cfg(not(windows))]
        self.leave_screen();
        event_loop.set_control_flow(ControlFlow::Poll);
    }

    fn finish_close(&mut self, event_loop: &ActiveEventLoop) {
        save_placement(&*self.store, self.tracker.get());
        self.closing = Self::limit_exit(EXIT_LIMIT);
        self.leave_screen();
        event_loop.exit();
    }

    fn leave_screen(&mut self) {
        #[cfg(windows)]
        self.end_subclass.take();
        self.surfaces.access.leave();
        self.drop_renderer();
        self.window = None;
    }

    fn closed_child(&mut self, event_loop: &ActiveEventLoop, id: u64, target: CloseTarget) {
        self.retire(id);
        if target == CloseTarget::Window {
            self.close(event_loop);
        } else {
            self.after(event_loop, Effect::Redraw);
        }
    }

    fn focus_lost(&mut self) {
        // Every pop-up, question and typed line is there on the way back. What is half done ends.
        self.focused = false;
        self.raise.focus_went();
        self.programs.out_of_sight();
        self.sync_html();
        self.surfaces.blink.restart();
        self.surfaces.access.blur();
        self.pointer.focus = controls::Focus::default();
        self.bar_press = None;
        self.cancel_pointer();
        self.widget_pointer.forget();
        self.cancel_composition();
        self.chrome_keys.clear();
        self.keyboard.focus_lost(&mut self.modifiers);
        if self.surfaces.front == Front::Tab
            && let Some(tab) = self.surfaces.tabs.as_mut()
        {
            tab.window_focus(false);
        }
    }

    /// An input method's event for the window. What comes while the input method is off belongs
    /// to a composition that is over.
    fn ime_input(&mut self, now: u64, event: Ime) -> Effect {
        let (layout, exclusive, _) = self.key_state(now);
        if self.ime_enabled(layout, exclusive) {
            self.ime_event(event)
        } else {
            Effect::None
        }
    }

    fn ime_event(&mut self, event: Ime) -> Effect {
        if self.surfaces.owner().is_some()
            || (self.pointer.focus.current().is_some() && !self.keyboard.page.active())
        {
            return Effect::None;
        }
        let description = match &event {
            Ime::Enabled => ImeDescription::Enabled,
            Ime::Preedit(text, cursor) => ImeDescription::preedit(text, *cursor),
            Ime::Commit(text) => ImeDescription::commit(text),
            Ime::Disabled => ImeDescription::Disabled,
        };
        log::debug!("ime {description}");
        match &event {
            Ime::Preedit(text, _) => {
                self.composing = !text.is_empty();
                self.composed.clone_from(text);
                if self.composing {
                    self.discard_ime_commit = false;
                    self.cancelled = None;
                }
            }
            Ime::Commit(text) => {
                self.composing = false;
                // Turning the input method off and on again queues Disabled and Enabled at once,
                // ahead of a commit that was already under way (Wayland: some engines commit
                // what they composed when they lose the text field). Its text gives it away.
                let late = self.cancelled.take().is_some_and(|old| old == *text);
                if std::mem::take(&mut self.discard_ime_commit) || late {
                    return Effect::None;
                }
            }
            Ime::Enabled | Ime::Disabled => {
                self.composing = false;
                self.discard_ime_commit = false;
            }
        }
        if self.keyboard.page.editing() {
            self.keyboard.page.preedit.clear();
            match event {
                Ime::Preedit(text, _) => self.keyboard.page.preedit = text,
                Ime::Commit(text) => {
                    if let Some(shell) = &self.shell {
                        self.keyboard.page.insert(shell, &text);
                    }
                }
                _ => {}
            }
            return Effect::Redraw;
        }
        if self.address_ime(&event) || self.find_ime(&event) || self.html_ime(&event) {
            return Effect::Redraw;
        }
        if self.tab_visible() {
            if matches!(event, Ime::Preedit(..) | Ime::Commit(_)) {
                self.surfaces.blink.restart();
            }
            if let Some(tab) = self.surfaces.tabs.as_mut() {
                match event {
                    Ime::Preedit(text, range) if tab.accepts_input() && !text.is_empty() => {
                        tab.preedit = Some((text, range));
                    }
                    Ime::Commit(text) => {
                        tab.preedit = None;
                        tab.ime_commit(&text);
                    }
                    _ => tab.preedit = None,
                }
            }
            Effect::Redraw
        } else {
            self.shell
                .as_mut()
                .map_or(Effect::None, |shell| ime(shell, &event))
        }
    }

    /// Returns true when Enter requests a fresh session for an ended tab.
    fn program_stroke(&mut self, now: u64, stroke: &Stroke) -> bool {
        let enter = matches!(stroke.code.as_str(), "Enter" | "NumpadEnter");
        if self.composing && enter {
            return false;
        }
        let Some(tab) = self.surfaces.tabs.as_mut() else {
            return enter && stroke.pressed && !stroke.repeat;
        };
        if tab.ended() {
            return enter && stroke.pressed && !stroke.repeat;
        }
        tab.program_key(now, &stroke.raw());
        false
    }

    fn tab_wake(&mut self, id: u64) -> Option<CloseTarget> {
        let now = self.started.elapsed().as_millis() as u64;
        let visible = self.tab_visible() && self.surfaces.active_id() == id;
        let motion_allowed = self.motion_allowed(self.visuals.visual_preferences());
        let tab = self.surfaces.get_mut(id)?;
        let before = (tab.title.clone(), tab.ended(), tab.failed);
        let update = tab.take_wake(now);
        tab.observe_foreground(now, false);
        let expired = tab.poll_io(now, true);
        if update.bell
            && (motion_allowed || !self.focused)
            && tab.ring_bell(now, self.focused)
            && let Some(window) = &self.window
        {
            os::bell_attention(window);
        }
        if let Some(target) = tab.finish_close(now, update.close_ack) {
            return Some(target);
        }
        viewer::deliver(
            tab,
            now,
            self.focused && visible,
            update.viewer,
            &mut self.clipboard,
        );
        let redraw = tab.take_chrome_dirty()
            || before.0 != tab.title
            || before.1 != tab.ended()
            || before.2 != tab.failed
            || (visible && (expired || !tab.held(now)));
        if update.bell && visible && self.focused {
            self.surfaces.access.bell(id);
        }
        if let Some(slot) = self.surfaces.tabs.by_id_mut(id) {
            slot.expire_title();
        }
        self.check_mouse_owner();
        if self.reveal_close_notice() {
            self.transfer_owner();
        }
        if !update.notices.is_empty() {
            if visible {
                self.tell_in_root(&update.notices);
            } else {
                // whatever is in front stays there; the tab's label and status say it too
                self.keyboard.root_notice(&update.notices);
            }
        }
        self.update_title();
        self.follow_overlay();
        if redraw && let Some(window) = &self.window {
            window.request_redraw();
        }
        None
    }

    fn route_stroke(&mut self, stroke: &Stroke, exclusive: bool, alternate: bool) -> TabKey {
        if stroke.pressed && !stroke.repeat {
            // The user goes on: an equal text committed from here on is a new one.
            self.cancelled = None;
        }
        let widget = self.surfaces.widget_ticket();
        if stroke.repeat {
            let captured = self.chrome_keys.get(&stroke.code);
            let active = match widget {
                Some((owner, generation)) => RepeatIn::Widget(owner, generation),
                None if self.surfaces.find.is_some() && !exclusive && self.tab_visible() => {
                    RepeatIn::Find
                }
                None if self.html_ready() => RepeatIn::Html,
                None => RepeatIn::Never,
            };
            if captured.is_some_and(|owner| *owner == RepeatIn::Never || *owner != active) {
                return TabKey::Consumed;
            }
        } else if self.chrome_keys.remove(&stroke.code).is_some() && !stroke.pressed {
            return TabKey::Consumed;
        }
        // The marked text has the keys already, also over a program's full screen.
        let alternate = alternate && self.surfaces.mark.is_none();
        let ctx = KeyContext {
            shown: self.shown() || self.keyboard.page.active(),
            tab_front: self.surfaces.front == Front::Tab,
            page: self.keyboard.page.active(),
            exclusive,
            alternate,
            platform: crate::input::Platform::native(),
        };
        if let Some(route) = self.html_route(stroke, ctx) {
            return route;
        }
        let route = self.surfaces.widget_route(stroke, ctx).unwrap_or_else(|| {
            route_tab_key(stroke, ctx, || {
                self.surfaces
                    .tabs
                    .as_ref()
                    .is_some_and(|tab| tab.state.with(|s| s.term.selection().is_some()))
            })
        });
        let route = if self.surfaces.address.is_some()
            && widget.is_none()
            && !ctx.page
            && !matches!(
                route,
                TabKey::Toggle
                    | TabKey::Switch
                    | TabKey::Select(_)
                    | TabKey::Console
                    | TabKey::Commands
                    | TabKey::Close
                    | TabKey::Control(_)
            ) {
            TabKey::Address
        } else {
            self.mark_route(self.find_route(route, ctx), ctx)
        };
        if stroke.pressed
            && !stroke.repeat
            && (widget.is_some()
                || (self.keyboard.page.in_preferences()
                    && matches!(stroke.logical.as_str(), "Escape" | "Enter"))
                || matches!(
                    route,
                    TabKey::Copy
                        | TabKey::Mark
                        | TabKey::Menu
                        | TabKey::Paste
                        | TabKey::ResetScene
                        | TabKey::Font(_)
                        | TabKey::Opacity { .. }
                        | TabKey::Find
                        | TabKey::Address
                        | TabKey::NewTab
                        | TabKey::Switch
                        | TabKey::Select(_)
                        | TabKey::Console
                        | TabKey::Commands
                        | TabKey::Control(_)
                ))
        {
            let repeat_in = match (route, widget) {
                (TabKey::Widget, Some((owner, generation))) => RepeatIn::Widget(owner, generation),
                (TabKey::Find, _) if self.surfaces.find.is_some() => RepeatIn::Find,
                _ => RepeatIn::Never,
            };
            self.chrome_keys.insert(stroke.code.clone(), repeat_in);
        }
        route
    }

    fn paste_in_tab(&mut self, now: u64, text: &str) {
        if let Some(tab) = self.surfaces.tabs.as_mut() {
            tab.paste(now, text);
        }
    }

    pub(crate) fn paste_clipboard(&mut self, now: u64) {
        match self.clipboard.take_text_retrying() {
            Ok(Some(text)) => self.paste_in_tab(now, &text),
            Ok(None) => {}
            Err(()) => {
                if let Some(tab) = self.surfaces.tabs.as_mut() {
                    tab.viewer_notice(now, "Paste failed: clipboard unavailable, try again".into());
                }
            }
        }
    }

    /// Whether the keys that close mean the tab. The question about a program came by itself, and is no menu of the
    /// window.
    fn closes_tab(&self) -> bool {
        let of_tab = self
            .surfaces
            .menu
            .as_ref()
            .is_some_and(|m| m.of_tab.is_some());
        match self.surfaces.owner() {
            Some(Owner::Window) => self.asks_program(),
            Some(Owner::Menu) => self.asks_program() || of_tab,
            _ => true,
        }
    }

    /// To Root, and from there back to where one was: the console or a tab. Where Root is hidden it is shown.
    fn switch_root(&mut self) {
        let back = self.surfaces.tabs.selected();
        let seen = self.surfaces.front == Front::Root && self.shown();
        self.choose(if seen { back } else { ROOT });
    }

    fn open_menu(&mut self) {
        if self.surfaces.owner().is_none() {
            if self.keyboard.page.active() {
                self.keyboard.dismiss();
                self.transfer_owner();
            }
            self.cancel_pointer();
            let mut menu = self.window_menu();
            menu::mark_frames(&mut menu.items, self.surfaces.frames.is_some());
            self.surfaces.menu = Some(menu);
            self.widget_pointer.layout = None;
            self.cancel_composition();
        }
    }

    fn open_preferences(&mut self) {
        self.surfaces.preferences_parent = self.surfaces.menu.take();
        self.widget_pointer.layout = None;
        if self.surfaces.preferences_parent.is_none() {
            self.surfaces.address = None;
        }
        self.cancel_pointer();
        self.cancel_composition();
        self.keyboard.dismiss();
        self.keyboard.page.preferences();
        self.keyboard.page.pointer_is_at(self.widget_pointer.point);
        self.transfer_owner();
    }

    fn dispatch_widget(&mut self, event_loop: &ActiveEventLoop, now: u64, outcome: MenuOutcome) {
        if self.html_answer(outcome) || self.program_answer(now, outcome) {
            return;
        }
        match self.window_choice(outcome) {
            Some(menu::Action::Root) => self.choose(ROOT),
            Some(menu::Action::NewTab) => self.new_tab(true, &tabs::Launchers::native()),
            Some(menu::Action::ToggleText) => self.toggle_overlay(event_loop),
            Some(menu::Action::ToggleFrames) => self.toggle_frames(),
            Some(menu::Action::CloseWindow) => self.close(event_loop),
            Some(_) => {}
            None => self.answer_widget(now, outcome),
        }
    }

    /// What was chosen in the window's menu, which goes with it. Settings and Help stay above it.
    fn window_choice(&mut self, outcome: MenuOutcome) -> Option<menu::Action> {
        let MenuOutcome::Activate(choice) = outcome else {
            return None;
        };
        if self.surfaces.owner() != Some(Owner::Menu) || choice == menu::Action::Preferences {
            return None;
        }
        let menu = self.surfaces.menu.as_mut().filter(|m| m.at.is_none())?;
        self.widget_pointer.layout = None;
        if choice == menu::Action::Help {
            menu.open_child(crate::keyboard::help_menu());
        } else {
            self.surfaces.menu = None;
            self.pointer.focus = controls::Focus::default();
        }
        Some(choice)
    }

    fn answer_widget(&mut self, now: u64, outcome: MenuOutcome) {
        match (self.surfaces.owner(), outcome) {
            (Some(Owner::Menu), MenuOutcome::Activate(menu::Action::Preferences)) => {
                self.open_preferences()
            }
            (Some(Owner::Menu), MenuOutcome::Activate(choice))
                if self.surfaces.menu.as_ref().is_some_and(|m| m.at.is_some()) =>
            {
                self.widget_pointer.layout = None;
                match self.surfaces.menu.take().and_then(|m| m.of_tab) {
                    Some(tab) => self.tab_choice(tab, choice),
                    None => self.terminal_choice(now, choice),
                }
            }
            (Some(Owner::Window | Owner::Tab), MenuOutcome::Activate(action)) => {
                let question = match action {
                    menu::Action::AllowKeyboard => Some(menu::Reserved::Keyboard),
                    menu::Action::TrustSshKey => Some(menu::Reserved::SshKey),
                    _ => None,
                };
                if let Some(expected) = question
                    && !(self.focused
                        && self.tab_visible()
                        && self.widget_pointer.shows_question(&self.surfaces, expected))
                {
                    return;
                }
                if action == menu::Action::Paste {
                    // The text may have been hidden under the question. Nothing is pasted unseen.
                    self.show_text();
                }
                if let Some(tab) = self.surfaces.tabs.as_mut() {
                    if action == menu::Action::AllowKeyboard {
                        // Pointer activation need not have passed through key().
                        tab.observe_foreground(now, true);
                    }
                    tab.answer_widget(now, action);
                    if action == menu::Action::AllowKeyboard {
                        self.surfaces.find = None;
                    }
                }
            }
            (Some(Owner::Menu), MenuOutcome::Back) => {
                self.surfaces.menu = None;
                self.menu_link = None;
            }
            _ => {}
        }
    }

    fn pointer_event(
        &mut self,
        event: &WindowEvent,
        now: f64,
        presented: Option<(xiu_core::scene::Camera, xiu_core::scene::Grid)>,
    ) -> Pointed {
        let pressed = match event {
            WindowEvent::MouseInput { state, .. } => state.is_pressed(),
            WindowEvent::Touch(t) => t.phase == winit::event::TouchPhase::Started,
            _ => false,
        };
        if pressed && self.pointer.focus.current().is_some() {
            self.pointer.focus = controls::Focus::default();
            self.redraw_scene();
        }
        self.rest_on_row(event, now as u64);
        if self.html_pointer(event, now as u64) {
            return Pointed::Page;
        }
        if let Some(raised) = self.raising(event, now) {
            return raised;
        }
        if !self.captures_pointer() && self.bar_event(event, &tabs::Launchers::native()) {
            return Pointed::Taken;
        }
        if let Some(outcome) =
            self.widget_pointer
                .event(&mut self.surfaces, self.pointer.layout(), event)
        {
            self.cancel_pointer();
            return Pointed::Widget(outcome);
        }
        if matches!(event, WindowEvent::CursorMoved { .. })
            && self.focused
            && !self.raise.takes()
            && self.widget_pointer.hover(&mut self.surfaces, now as u64)
        {
            self.redraw_scene();
        }
        let page = self.surfaces.owner().is_none() && self.keyboard.page.active();
        if page
            && let Some(shell) = &mut self.shell
            && let Some((_, grid)) = presented
        {
            self.keyboard
                .pointer(now as u64, event, grid.cell, grid.margins, shell);
            let point = match event {
                WindowEvent::Touch(t) => Some((t.location.x, t.location.y)),
                _ => self.widget_pointer.point,
            };
            let beside = self.keyboard.page.take_outside();
            if point
                .is_some_and(|(x, y)| self.pointer.layout().zone(x, y) == controls::Zone::Content)
            {
                if beside {
                    // Beside the panel and all it lies on: they close, down to the text.
                    self.keyboard.dismiss();
                }
                if let WindowEvent::CursorMoved { position, .. } = event {
                    // The buttons and the edges of the window learn that the mouse has left them.
                    let left = self.pointer.moved(position.x, position.y);
                    return Pointed::Window(Outcome {
                        redraw: true,
                        ..left
                    });
                }
                return Pointed::Taken;
            }
            self.sync_surfaces();
        }
        let mut outcome = pointer(&mut self.pointer, event, now).unwrap_or_default();
        outcome.redraw |= page;
        self.scene_pointer(event, presented, now as u64);
        Pointed::Window(outcome)
    }

    fn key(&mut self, event_loop: &ActiveEventLoop, event: KeyEvent) {
        let now = self.started.elapsed().as_millis() as u64;
        self.surfaces.blink.key(event.state.is_pressed());
        if self.tab_visible()
            && let Some(tab) = self.surfaces.tabs.as_mut()
        {
            tab.observe_foreground(now, true);
        }
        let (layout, exclusive, alternate) = self.key_state(now);
        if exclusive && !self.keyboard.page.editing() {
            self.cancel_composition();
        } else if self.composing && self.keyboard.page.editing() {
            return;
        }
        let stroke = self
            .keyboard
            .stroke_for_layout(&event, self.modifiers, layout);
        if stroke.pressed {
            self.message_read();
            self.clear_html_error();
        }
        if !exclusive
            && !self.keyboard.page.active()
            && self.surfaces.owner().is_none()
            && let Some(outcome) = self.ring_key(&stroke)
        {
            self.chrome_keys
                .insert(stroke.code.clone(), RepeatIn::Never);
            self.act(event_loop, outcome);
            self.follow_overlay();
            return;
        }
        match self.route_stroke(&stroke, exclusive, alternate) {
            TabKey::ResetScene => self.reset_scene_key(),
            TabKey::Font(key) => {
                self.surfaces.zoom(key);
                self.after(event_loop, Effect::Redraw);
            }
            TabKey::Opacity { more } => {
                self.step_opacity(more, now);
                self.after(event_loop, Effect::Redraw);
            }
            TabKey::Toggle => self.toggle_overlay(event_loop),
            TabKey::Control(symbol) => {
                self.act(event_loop, ring::pressed(symbol));
                self.follow_overlay();
            }
            TabKey::Switch => {
                self.cycle(stroke.mods.shift_key(), true);
                self.after(event_loop, Effect::Redraw);
            }
            TabKey::Console => {
                self.switch_to(CONSOLE);
                self.after(event_loop, Effect::Redraw);
            }
            TabKey::Commands => {
                self.switch_root();
                self.after(event_loop, Effect::Redraw);
            }
            TabKey::Select(n) => {
                self.tab_request(
                    xiu_command::TabRequest::Select(n),
                    true,
                    &tabs::Launchers::native(),
                );
                self.after(event_loop, Effect::Redraw);
            }
            TabKey::NewTab => {
                self.new_tab(true, &tabs::Launchers::native());
                self.after(event_loop, Effect::Redraw);
            }
            TabKey::Address => {
                self.address_key(&stroke, &tabs::Launchers::native());
                self.after(event_loop, Effect::Redraw);
            }
            TabKey::Close => {
                let target = if self.closes_tab() {
                    CloseTarget::Tab
                } else {
                    CloseTarget::Window
                };
                self.ask_close(event_loop, target);
            }
            TabKey::Paste => {
                self.paste_clipboard(now);
                self.after(event_loop, Effect::Redraw);
            }
            TabKey::Widget => {
                let outcome =
                    self.surfaces
                        .widget_key(&stroke, now, self.widget_pointer.layout.as_ref());
                self.dispatch_widget(event_loop, now, outcome);
                self.after(event_loop, Effect::Redraw);
            }
            TabKey::InterruptPaste => {
                if let Some(tab) = self.surfaces.tabs.as_mut() {
                    tab.interrupt(now);
                }
                self.after(event_loop, Effect::Redraw);
            }
            TabKey::Copy => self.copy_selection(),
            TabKey::Menu => {
                self.key_menu(now);
                self.after(event_loop, Effect::Redraw);
            }
            TabKey::Mark => {
                self.mark_key(&stroke);
                self.after(event_loop, Effect::Redraw);
            }
            TabKey::Find => {
                self.find_key(&stroke);
                self.after(event_loop, Effect::Redraw);
            }
            TabKey::Consumed => self.act_on_page(event_loop),
            TabKey::Scroll(motion) => {
                if let Some(tab) = self.surfaces.tabs.as_mut() {
                    tab.scroll(motion);
                }
                self.after(event_loop, Effect::Redraw);
            }
            TabKey::Program => {
                if self.program_stroke(now, &stroke) {
                    self.chrome_keys
                        .insert(stroke.code.clone(), RepeatIn::Never);
                    self.retry_start(&tabs::Launchers::native());
                    self.after(event_loop, Effect::Redraw);
                }
            }
            TabKey::Page | TabKey::Root => {
                let Some(shell) = &mut self.shell else { return };
                if self.keyboard.page.editing()
                    && stroke.pressed
                    && is_paste(&event.logical_key, event.physical_key, self.modifiers)
                {
                    if !stroke.repeat
                        && let Some(text) = self.clipboard.text()
                    {
                        self.keyboard.page.insert(shell, &text);
                        self.after(event_loop, Effect::Redraw);
                    }
                    return;
                }
                if stroke.pressed
                    && (stroke.logical == "Enter"
                        || stroke.logical == "Tab"
                        || stroke.mods.control_key()
                        || stroke.logical == "Insert")
                {
                    self.surfaces.tabs.tell(shell);
                }
                let effect = match self.keyboard.route(shell, &stroke, now) {
                    Route::Taken(effect) => effect,
                    _ if !stroke.pressed => return,
                    route
                        if matches!(route, Route::Paste)
                            || is_paste(&event.logical_key, event.physical_key, self.modifiers) =>
                    {
                        self.clipboard
                            .text()
                            .map_or(Effect::None, |text| self.keyboard.paste(shell, &text, now))
                    }
                    _ => {
                        let key =
                            shell_key(&event.logical_key, event.text.as_deref(), self.modifiers);
                        if key == Some(xiu_core::shell::Key::Enter)
                            && !stroke.repeat
                            && self.focused
                            && let Some(action) = shell.submit_local()
                        {
                            self.keyboard.dismiss();
                            self.local_action(now, action);
                            self.chrome_keys
                                .insert(stroke.code.clone(), RepeatIn::Never);
                            Effect::Redraw
                        } else {
                            key.map_or(Effect::None, |k| {
                                commands::key(&mut self.keyboard, shell, k, now)
                            })
                        }
                    }
                };
                self.dispatch_editor_tabs(&stroke, &tabs::Launchers::native());
                self.after(event_loop, effect);
            }
        }
    }
}

/// Work on the renderer outside a frame. A surface or a device that is gone panics there as it does in a frame, and
/// costs the renderer, not the window with its tabs: `fault` has it started again.
fn on_renderer<R>(renderer: &mut R, fault: &mut Option<Fault>, work: impl FnOnce(&mut R)) {
    if let Err(failed) = guarded(|| work(renderer)) {
        // The first one: another can follow from it.
        fault.get_or_insert(failed);
    }
}

/// `prepared`, unless the graphics library reported an error meanwhile: the frame ends there then, as with a panic, and
/// the tab it was prepared from is known. Not a panic of its own: the error is told already.
fn without_error<T>(errors: &Errors, prepared: T) -> T {
    if errors.any() {
        std::panic::resume_unwind(Box::new("a graphics error"));
    }
    prepared
}

/// How long quitting may take with everything in it: the four seconds of the tabs at most (`Budget::Windows` and the
/// second for the close), and an exit after them.
const QUIT_LIMIT: Duration = EXIT_LIMIT.saturating_add(Duration::from_secs(4));

fn save_placement(store: &dyn PlaceStore, tracker: PlaceTracker) {
    if let Some(place) = tracker.to_keep() {
        match store.save(&place) {
            Ok(()) => log::info!("kept the window place {place:?}"),
            Err(e) => log::warn!("the window place could not be kept: {e}"),
        }
    }
}

#[path = "commands.rs"]
mod commands;

impl ApplicationHandler<UserEvent> for Xiu {
    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: UserEvent) {
        if self.shutdown.is_some() {
            return;
        }
        match event {
            UserEvent::EndSession => {
                #[cfg(windows)]
                if self.end_complete.load(std::sync::atomic::Ordering::Acquire) {
                    event_loop.exit();
                }
                #[cfg(unix)]
                {
                    self.shutdown = Some(Shutdown::start(
                        &self.surfaces.sessions,
                        Budget::Sigterm,
                        self.started.elapsed(),
                        || save_placement(&*self.store, self.tracker.get()),
                    ));
                }
            }
            other => commands::event(self, event_loop, other),
        }
    }

    fn exiting(&mut self, _: &ActiveEventLoop) {
        commands::stop();
    }

    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        commands::resume(self, event_loop);
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        if let Some(plan) = &mut self.shutdown {
            match plan.tick(self.started.elapsed()) {
                Some(at) => event_loop.set_control_flow(ControlFlow::WaitUntil(self.started + at)),
                None => {
                    self.closing = Self::limit_exit(EXIT_LIMIT);
                    self.leave_screen();
                    event_loop.exit();
                }
            }
            return;
        }
        commands::sync(self);
        // A reader presses there without a key or a pointer.
        self.act_on_page(event_loop);
        self.recover_fault(event_loop, None);
        if self.rebuild.take_due(self.started.elapsed()) {
            self.rebuild_renderer(event_loop);
        }
        if self.window.is_some()
            && !self.revealed
            && self.exit_code == 0
            && retry_due(Instant::now(), self.first_retry_at)
        {
            self.try_first_frame(event_loop);
        }
        if !self.revealed
            && let Some(due) = self.rebuild.due()
        {
            // No event comes for a window that was never shown.
            event_loop.set_control_flow(ControlFlow::WaitUntil(self.started + due));
        }
        if self.revealed {
            let now = self.started.elapsed().as_millis() as u64;
            let mut redraw = self.keyboard.tick(now);
            redraw |= self.motion.tick(now);
            redraw |= self.widget_pointer.tick(&mut self.surfaces, now);
            redraw |= self.flush_file_drop(now);
            let rebuild = self.rebuild.due().map(|due| due.as_millis() as u64 + 1);
            let mut deadline = [self.keyboard.deadline(), self.motion.wheel_idle, rebuild]
                .into_iter()
                .flatten()
                .min();
            redraw |= self.surfaces.end_sign(now);
            redraw |= self.tell_unopened(now);
            self.sync_row();
            redraw |= self.poll_html(now, &mut deadline);
            redraw |= self.poll_folders(now, &mut deadline);
            redraw |= self.open_chosen(&tabs::Launchers::native());
            redraw |= self.move_html(now, self.window_seen(), &mut deadline);
            if let Some((id, target)) = self.poll_tabs(now, &mut redraw, &mut deadline) {
                self.closed_child(event_loop, id, target);
                // Recompute all remaining deadlines after removal.
                event_loop.set_control_flow(ControlFlow::Poll);
                return;
            }
            redraw |= self.tick_selection(now);
            deadline = deadline
                .into_iter()
                .chain(self.surfaces.sign_deadline())
                .chain(self.motion.scroll_deadline())
                .chain(self.widget_pointer.rest_deadline())
                .min();
            let (blink_redraw, deadline) = self.blink_wait(now, deadline);
            if redraw {
                self.after(event_loop, Effect::Redraw);
            } else if blink_redraw && let Some(window) = &self.window {
                window.request_redraw();
            }
            let deadline = self.frames_wait(event_loop, redraw || blink_redraw, deadline);
            event_loop.set_control_flow(deadline.map_or(ControlFlow::Wait, |ms| {
                ControlFlow::WaitUntil(self.started + Duration::from_millis(ms))
            }));
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        let _input = (xiu_perf::enabled()
            && matches!(
                &event,
                WindowEvent::KeyboardInput { .. }
                    | WindowEvent::Ime(_)
                    | WindowEvent::MouseInput { .. }
                    | WindowEvent::MouseWheel { .. }
            ))
        .then(xiu_perf::input::dispatch);
        if self.shutdown.is_some() {
            return;
        }
        if self.file_event(&event) {
            self.after(event_loop, Effect::Redraw);
            return;
        }
        match event {
            WindowEvent::CloseRequested => {
                log::debug!("close requested");
                self.close(event_loop);
            }
            WindowEvent::Resized(size) => {
                log::debug!("resized to {}x{}", size.width, size.height);
                // the window's size now: a Resized queued while it was opening can be out of date
                if let (Some(window), Some(renderer)) = (&self.window, &mut self.renderer) {
                    let now = window.inner_size();
                    on_renderer(renderer, &mut self.renderer_fault, |r| {
                        r.resize((now.width, now.height));
                    });
                }
                self.close_tab_menu();
                self.resize_tab(self.size());
                // the border follows the edges; maximised, there is none
                if let Some(window) = self.window.clone() {
                    let now = window.inner_size();
                    self.pointer.set_size((now.width, now.height));
                    self.pointer.set_restore(os::is_maximised(&window));
                    self.update_pointer_icon();
                }
                self.observe();
                self.tell_refresh();
                self.misses.rearm();
                if self.revealed {
                    // drawn at once, at the new size: the old frame is never stretched to fit
                    self.draw_or_recover(event_loop);
                }
            }
            WindowEvent::Moved(pos) => {
                log::debug!("moved to {},{}", pos.x, pos.y);
                self.observe();
                self.tell_refresh();
                // where the window is now: two presses on the strip are compared on the screen,
                // as Windows compares them (`Pointer::window_at`)
                let _ = pointer(&mut self.pointer, &event, 0.0);
            }
            WindowEvent::RedrawRequested => {
                if self.revealed {
                    self.draw_or_recover(event_loop);
                }
            }
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                log::debug!("scale factor now {scale_factor}");
                self.tell_refresh();
                // the text follows the monitor's DPI; the Resized that follows draws it
                if let Some(renderer) = &mut self.renderer {
                    on_renderer(renderer, &mut self.renderer_fault, |r| {
                        r.set_scale(scale_factor);
                    });
                }
                self.reflow(self.size());
                self.pointer.set_scale(scale_factor);
                self.update_pointer_icon();
                if let Some(window) = &self.window {
                    // under X11 it has every size since the window opened
                    #[cfg(windows)]
                    os::window_icon::show(window, scale_factor);
                    window.request_redraw();
                }
            }
            WindowEvent::Occluded(occluded) => {
                log::debug!("occluded: {occluded}");
                self.occluded = occluded;
                if !occluded {
                    self.tell_refresh();
                }
                if occluded {
                    self.end_tube();
                    if let Some(renderer) = &mut self.renderer {
                        renderer.pause_scheme();
                    }
                }
                if !occluded && let Some(window) = &self.window {
                    self.misses.rearm();
                    window.request_redraw();
                }
            }
            WindowEvent::Focused(false) => {
                self.focus_lost();
                self.after(event_loop, Effect::Redraw);
            }
            WindowEvent::Focused(true) => {
                #[cfg(target_os = "linux")]
                if let Some(desktop) = &mut self.desktop {
                    desktop.focused();
                }
                self.focus_gained(self.started.elapsed().as_secs_f64() * 1000.0);
                // a compositing manager may have been started or ended meanwhile
                #[cfg(target_os = "linux")]
                self.ask_ground();
                self.follow_overlay();
                if self.surfaces.front == Front::Tab
                    && let Some(tab) = self.surfaces.tabs.as_mut()
                {
                    tab.window_focus(true);
                }
                self.after(event_loop, Effect::Redraw);
            }
            WindowEvent::KeyboardInput {
                event,
                is_synthetic: false,
                ..
            } if self.focused => self.key(event_loop, event),
            WindowEvent::ModifiersChanged(m) => {
                log::debug!("modifiers {:?}", m.state());
                self.set_modifiers(m.state());
            }
            WindowEvent::Ime(event) => {
                let now = self.started.elapsed().as_millis() as u64;
                let effect = self.ime_input(now, event);
                self.after(event_loop, effect);
            }
            WindowEvent::CursorMoved { .. }
            | WindowEvent::CursorLeft { .. }
            | WindowEvent::MouseInput { .. }
            | WindowEvent::Touch(_) => {
                log::debug!("pointer {event:?}");
                let now = self.started.elapsed().as_secs_f64() * 1000.0;
                match self.pointer_event(
                    &event,
                    now,
                    self.renderer.as_ref().and_then(Renderer::last_presented),
                ) {
                    Pointed::Page => self.act_on_page(event_loop),
                    Pointed::Taken => self.after(event_loop, Effect::Redraw),
                    Pointed::Widget(outcome) => {
                        self.dispatch_widget(event_loop, now as u64, outcome);
                        self.after(event_loop, Effect::Redraw);
                    }
                    Pointed::Window(outcome) => self.act(event_loop, outcome),
                }
            }
            WindowEvent::CursorEntered { .. } => log::debug!("pointer entered"),
            WindowEvent::MouseWheel { delta, phase, .. } => {
                let presented = self.renderer.as_ref().and_then(Renderer::last_presented);
                if self.popup_wheel(&event, presented.map(|(_, grid)| grid)) {
                    self.after(event_loop, Effect::Redraw);
                    return;
                }
                if self.html_wheel(delta) {
                    return;
                }
                log::debug!("wheel {delta:?} {phase:?}");
                if self.tab_visible() {
                    self.tab_wheel(delta);
                    self.after(event_loop, Effect::Redraw);
                    return;
                }
                let Some((camera, grid)) =
                    self.renderer.as_ref().and_then(Renderer::last_presented)
                else {
                    return;
                };
                if self.hit(Some((camera, grid))).is_none() {
                    return;
                }
                let row = grid.cell.height;
                if self.scene_wheel(delta, row, false, self.started.elapsed().as_millis() as u64) {
                    return;
                }
                let rows = self.wheel.rows(delta, row);
                if let Some(shell) = &mut self.shell {
                    let effect = shell.scroll_by(rows);
                    self.after(event_loop, effect);
                }
            }
            _ => {}
        }
    }
}

/// When run() began: the first frame's line says the time since.
static STARTED: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();

pub struct StartupError {
    code: i32,
    diagnostic: String,
}

impl StartupError {
    pub fn report(self) -> i32 {
        log::error!("{}", self.diagnostic.replace('\n', " "));
        #[cfg(target_os = "linux")]
        notice::startup(
            if self.code == EXIT_NO_WINDOW {
                notice::Failure::Display
            } else {
                notice::Failure::Adapter
            },
            &self.diagnostic,
            &[],
        );
        #[cfg(not(target_os = "linux"))]
        notice::error(APP_TITLE, &self.diagnostic);
        self.code
    }
}

/// Only failures before the shell starts are eligible for Classic fallback.
pub fn run(animation: bool, page: Option<std::path::PathBuf>) -> Result<i32, StartupError> {
    let _ = STARTED.set(Instant::now());
    let location = state_location(|k| std::env::var_os(k));
    log::info!("{APP_TITLE} {} starting", xiu_command::VERSION);
    let order = attempt_order(std::env::var(BACKEND_ENV).ok().as_deref());
    #[cfg(not(target_os = "linux"))]
    let store = open_store(location);
    #[cfg(not(target_os = "linux"))]
    let result = EventLoop::<UserEvent>::with_user_event().build();
    #[cfg(target_os = "linux")]
    let result = os::linux::event_loop::<UserEvent>();
    let event_loop = match result {
        Ok(l) => l,
        Err(e) => {
            let diagnostic = format!("{APP_TITLE} cannot start its window system: {e}");
            return Err(StartupError {
                code: EXIT_NO_WINDOW,
                diagnostic,
            });
        }
    };
    #[cfg(target_os = "linux")]
    let wayland = winit::platform::wayland::EventLoopExtWayland::is_wayland(&event_loop);
    #[cfg(target_os = "linux")]
    let store = if wayland {
        xiu_core::state::wayland_store(location)
    } else {
        open_store(location)
    };
    let events = WakeSender::new(event_loop.create_proxy(), |p, event| {
        p.send_event(event).is_ok()
    });
    #[cfg(unix)]
    let _sigterm = os::sigterm::install(events.clone()).map_err(|_| {
        log::warn!("end-session: signal bridge unavailable");
    });
    let mut xiu = Xiu::new(events, store, order, animation);
    xiu.start_row();
    xiu.html.open_first(page);
    xiu.html.look_in(xiu_core::found::Sources::of_account(|k| {
        std::env::var(k).ok()
    }));
    xiu.profiles = ProfileStore::of_account(|k| std::env::var_os(k));
    #[cfg(target_os = "linux")]
    {
        xiu.desktop = os::Monitor::start(xiu.visuals.clone(), xiu.events.clone());
        xiu.backend = if wayland {
            Backend::Wayland
        } else {
            Backend::X11
        };
        xiu.pointer.defer_strip_drag();
    }
    xiu.trace.folder = xiu_core::profile_store::profiles_folder(|k| std::env::var_os(k));
    match guarded(|| event_loop.run_app(&mut xiu)) {
        Ok(Ok(())) => {}
        Ok(Err(e)) => {
            log::error!("the event loop ended with an error: {e}");
            if xiu.exit_code == 0 {
                xiu.exit_code = EXIT_NO_WINDOW;
            }
        }
        Err(fault) => {
            let text = xiu.crashed(fault);
            #[cfg(target_os = "linux")]
            notice::startup(notice::Failure::Fault, &text, &xiu.trace.lines());
            #[cfg(not(target_os = "linux"))]
            notice::error(APP_TITLE, &text);
        }
    }
    let dropped = xiu.events.dropped();
    if dropped != 0 {
        log::debug!("dropped {dropped} user events");
    }
    log::info!("closed (exit code {})", xiu.exit_code);
    match xiu.startup_error.take() {
        Some(diagnostic) => Err(StartupError {
            code: xiu.exit_code,
            diagnostic,
        }),
        None => Ok(xiu.exit_code),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::recover::tests::Folder;
    use crate::tab::tests::Harness;
    use std::sync::mpsc::Receiver;
    use xiu_core::menu;
    use xiu_pty::lifecycle::Kind;
    use xiu_term::layout::Layout as KeyLayout;

    #[test]
    fn demo_commands_survive_restart_and_only_selected_demos_tick() {
        use xiu_core::shell::Key;
        let mut x = empty_ui(WakeSender::new((), |_, _| true));
        let registry = crate::schemes::registry();
        let restart = |x: &mut Xiu<()>| {
            let mut shell = test_shell();
            crate::schemes::start(&mut shell, &registry, x.store.as_ref());
            assert!(!shell.overlay(), "the window starts without the text");
            shell.set_overlay(true);
            shell.resize(100, 24);
            x.shell = Some(shell);
        };
        let enter = |x: &mut Xiu<()>, line: &str| {
            let shell = x.shell.as_mut().unwrap();
            commands::key(&mut x.keyboard, shell, Key::Text(line.into()), 0);
            commands::key(&mut x.keyboard, shell, Key::Enter, 1);
            x.sync_console();
        };
        restart(&mut x);
        assert_eq!(x.shell.as_ref().unwrap().scheme(), None);
        assert_eq!(x.animation_time(os::VisualPreferences::default()), None);
        enter(&mut x, "scheme set BALL");
        assert_eq!(x.store.load_scheme().unwrap().as_deref(), Some("ball"));
        restart(&mut x);
        assert_eq!(x.shell.as_ref().unwrap().scheme(), Some("ball"));
        assert!(x.animation_time(os::VisualPreferences::default()).is_some());
        let reduced = os::VisualPreferences {
            reduced_motion: true,
            ..Default::default()
        };
        assert_eq!(x.animation_time(reduced), None);
        assert!(!keeps_drawing(
            x.animation_time(reduced).is_some(),
            true,
            true
        ));
        assert!(!x.motion_allowed(reduced));
        enter(&mut x, "scheme set missing");
        assert!(
            x.shell
                .as_ref()
                .unwrap()
                .lines()
                .any(|l| l.text.contains("no scheme called missing"))
        );
        assert_eq!(x.store.load_scheme().unwrap().as_deref(), Some("ball"));
        enter(&mut x, "scheme set none");
        assert_eq!(x.animation_time(os::VisualPreferences::default()), None);
        assert_eq!(x.store.load_scheme().unwrap().as_deref(), Some("none"));
        restart(&mut x);
        assert_eq!(x.shell.as_ref().unwrap().scheme(), None);
        assert_eq!(x.animation_time(os::VisualPreferences::default()), None);
    }

    pub(super) fn ui(tab: Tab) -> Xiu<()> {
        let mut x = empty_ui(WakeSender::new((), |_, _| true));
        x.surfaces.attempted = true;
        x.surfaces.front = Front::Tab;
        assert_eq!(x.surfaces.tabs.push("shell://", "Shell"), tab.id);
        x.surfaces.attach(tab);
        x.transfer_owner();
        x
    }

    pub(crate) fn replay_surfaces(tabs: impl IntoIterator<Item = Tab>) -> Surfaces {
        let mut surfaces = Surfaces {
            front: Front::Tab,
            ..Surfaces::default()
        };
        for tab in tabs {
            assert_eq!(surfaces.tabs.push("shell://", "Shell"), tab.id);
            surfaces.attach(tab);
        }
        surfaces
    }

    pub(crate) fn replay_frame<T>(
        surfaces: &mut Surfaces,
        now: u64,
        read: impl FnOnce(&xiu_term::Term, CellLook) -> T,
    ) -> Option<T> {
        match surfaces.frame(
            true,
            true,
            now,
            &mut (),
            |_, t, look, _| read(t, look),
            |_, t, _| t,
        ) {
            FrameInput::Tab(frame) => Some(frame),
            FrameInput::Hold => None,
            FrameInput::Root => panic!("expected a tab surface"),
        }
    }

    fn test_shell() -> Shell {
        commands::native_shell(ShellInfo {
            version: String::new(),
            renderer: String::new(),
            adapter: String::new(),
            account: String::new(),
        })
    }

    pub(super) fn empty_ui<P: Clone + Send + Sync + 'static>(wakes: WakeSender<P>) -> Xiu<P> {
        let mut x = Xiu::new(wakes, open_store(None), vec![], false);
        let mut shell = test_shell();
        shell.set_overlay(true);
        shell.resize(120, 20);
        x.shell = Some(shell);
        x.focused = true;
        x
    }

    pub(crate) fn first_show<P: Clone + Send + Sync + 'static>(
        wakes: WakeSender<P>,
        starter: &dyn Starter,
        steps: &[(bool, usize, Front)],
        calls: impl Fn() -> usize,
    ) -> (Surfaces, Vec<String>) {
        let mut x = empty_ui(wakes);
        let host = tabs::Launchers {
            shell: starter,
            wsl: starter,
            ssh: starter,
            telnet: starter,
        };
        for &(shown, expected, front) in steps {
            x.shell.as_mut().unwrap().set_overlay(shown);
            x.startup(&host);
            assert_eq!(calls(), expected);
            assert_eq!(x.surfaces.front, front);
        }
        let rows = x.keyboard.view(x.shell.as_ref().unwrap(), 0).rows;
        (x.surfaces, rows.into_iter().map(|r| r.text).collect())
    }

    pub(crate) fn stroke(code: &str, logical: &str) -> Stroke {
        Stroke {
            unshifted: None,
            code: code.into(),
            scan: None,
            logical: logical.into(),
            text: None,
            pressed: true,
            repeat: false,
            mods: ModifiersState::empty(),
            altgr: false,
            caps: false,
            numlock: None,
        }
    }

    /// Exercise the same native composition and logging path as WindowEvent::Ime
    /// before returning the channel-backed tab to the capture-logger test.
    pub(crate) fn receive_preedit(tab: Tab, value: &str) -> Tab {
        let mut x = ui(tab);
        x.ime_event(Ime::Preedit(value.to_owned(), None));
        let tab = x.surfaces.tabs.current_mut().unwrap().pty.take().unwrap();
        assert_eq!(tab.preedit.as_ref().unwrap().0, value);
        tab
    }

    #[test]
    fn preferences_before_first_show_own_ime_and_restore_the_original_surface() {
        let h = Harness::new(Kind::Linux);
        for mut x in [empty_ui(WakeSender::new((), |_, _| true)), ui(h.tab)] {
            let id = x.surfaces.active_id();
            let shown = id != ROOT;
            x.shell.as_mut().unwrap().set_overlay(shown);
            x.open_menu();
            let choice = menu::activate(x.surfaces.menu.as_mut().unwrap(), 3);
            x.answer_widget(0, choice);
            assert!(x.keyboard.page.in_preferences());
            assert_eq!(x.surfaces.owner(), None);
            assert!(!x.ime_enabled(KeyLayout::System, true));
            let press = |x: &mut Xiu<()>, name| {
                let key = stroke(name, name);
                assert_eq!(x.route_stroke(&key, true, false), TabKey::Page);
                x.keyboard.route(x.shell.as_mut().unwrap(), &key, 0);
                x.sync_surfaces();
            };
            for key in ["End", "ArrowUp", "ArrowUp", "Enter"] {
                press(&mut x, key);
            }
            assert!(x.keyboard.page.editing());
            assert!(x.ime_enabled(KeyLayout::System, true));
            x.ime_event(Ime::Preedit("修".into(), None));
            x.follow_overlay();
            assert_eq!(x.keyboard.page.preedit, "修");
            x.ime_event(Ime::Commit("修".into()));
            press(&mut x, "Enter");
            assert!(x.shell.as_ref().unwrap().profiles().get("修").is_some());
            press(&mut x, "Escape");
            assert!(!x.keyboard.page.active());
            // One step back: the menu the settings were opened from, on their row. Esc once
            // more leaves the menu for what was there before.
            let back = x.surfaces.widget().expect("the menu is back");
            assert_eq!(back.items[back.focus].action, menu::Action::Preferences);
            let outcome = x.surfaces.widget_key(&stroke("Escape", "Escape"), 0, None);
            x.answer_widget(0, outcome);
            assert_eq!(x.surfaces.owner(), None);
            assert_eq!(x.shown(), shown);
            assert_eq!(x.surfaces.attempted, shown);
            assert_eq!(x.surfaces.active_id(), id);
            let mut release = stroke("Escape", "Escape");
            release.pressed = false;
            assert_eq!(x.route_stroke(&release, false, false), TabKey::Consumed);
            assert!(h.writes.try_recv().is_err());
            assert_eq!(x.shell.as_ref().unwrap().input().0, "");
            if shown {
                assert!(x.tab_visible());
                assert_eq!(
                    x.route_stroke(&stroke("KeyX", "x"), false, false),
                    TabKey::Program
                );
            }
        }
    }

    #[test]
    fn keyboard_opens_menu_and_returns_to_its_button_then_the_tab() {
        let h = Harness::new(Kind::Linux);
        let mut x = ui(h.tab);
        let mut entry = stroke("F6", "F6");
        entry.mods = ModifiersState::CONTROL | ModifiersState::SHIFT;
        let press = |x: &mut Xiu<()>, key: Stroke| x.ring_key(&key).unwrap().action;
        assert_eq!(press(&mut x, entry), None);
        assert_eq!(press(&mut x, stroke("End", "End")), None);
        assert_eq!(press(&mut x, stroke("Space", "Space")), Some(Action::Menu));
        x.open_menu();
        for name in ["s", "Space"] {
            let outcome = x.surfaces.widget_key(&stroke(name, name), 0, None);
            x.answer_widget(0, outcome);
        }
        assert!(x.keyboard.page.in_preferences());
        x.keyboard
            .route(x.shell.as_mut().unwrap(), &stroke("Escape", "Escape"), 1);
        x.sync_surfaces();
        let parent = x.surfaces.widget().unwrap();
        assert_eq!(parent.items[parent.focus].action, menu::Action::Preferences);
        for name in ["v", "ArrowRight", "Escape", "Escape"] {
            let outcome = x.surfaces.widget_key(&stroke(name, name), 0, None);
            x.answer_widget(0, outcome);
        }
        assert!(x.surfaces.owner().is_none());
        assert_eq!(x.pointer.chrome(true).focus, Some(controls::Symbol::Menu));
        assert_eq!(press(&mut x, stroke("Escape", "Escape")), None);
        assert_eq!(x.pointer.chrome(true).focus, None);
        assert_eq!(
            x.route_stroke(&stroke("Tab", "Tab"), false, false),
            TabKey::Program
        );
        assert!(h.writes.try_recv().is_err());
    }

    #[test]
    fn escaping_menu_restores_the_key_owner_on_either_surface() {
        let mut x = ui(Harness::new(Kind::Linux).tab);
        for (front, expected) in [(Front::Tab, TabKey::Program), (Front::Root, TabKey::Root)] {
            x.surfaces.front = front;
            x.transfer_owner();
            x.open_menu();
            assert_eq!(x.surfaces.owner(), Some(Owner::Menu));
            let key = stroke("KeyA", "a");
            assert_eq!(x.route_stroke(&key, false, false), TabKey::Widget);
            let outcome = x.surfaces.widget_key(&stroke("Escape", "Escape"), 0, None);
            x.answer_widget(1, outcome);
            assert_eq!(x.surfaces.owner(), None);
            assert_eq!(x.surfaces.front, front);
            assert_eq!(x.route_stroke(&key, false, false), expected);
        }
    }

    pub(super) fn recv<T>(rx: &Receiver<T>) -> T {
        rx.recv_timeout(Duration::from_secs(4))
            .expect("stand-in event")
    }

    #[test]
    fn the_frame_uses_only_the_visible_surface_and_the_tabs_cursor_and_id() {
        let h = Harness::new(Kind::Linux);
        let mut x = ui(h.tab);
        for front in [Front::Root, Front::Tab] {
            assert_eq!(frame_input(false, front, Some(())), FrameInput::<()>::Root);
        }
        assert_eq!(
            frame_input(true, Front::Root, Some(())),
            FrameInput::<()>::Root
        );
        for (bytes, expected) in [
            (
                b"first".as_slice(),
                FrameInput::Tab(CellLook {
                    identity: 1,
                    cursor_visible: true,
                    blink_on: true,
                }),
            ),
            (
                b"\x1b[?25l",
                FrameInput::Tab(CellLook {
                    identity: 1,
                    cursor_visible: false,
                    blink_on: true,
                }),
            ),
            (b"\x1b[?2026h", FrameInput::Hold),
        ] {
            h.output.send(bytes.to_vec()).unwrap();
            recv(&h.wakes);
            x.tab_wake(1);
            let frame = x.surfaces.frame(
                x.shown(),
                x.focused,
                0,
                &mut (),
                |_, _, look, _| look,
                |_, look, _| look,
            );
            assert_eq!(frame, expected);
        }
    }

    #[test]
    fn the_reader_enters_between_locked_prepare_and_surface_acquire() {
        use std::sync::mpsc;
        use xiu_core::frame::{Acquired, FrameSurface, present};

        struct Surface(Vec<&'static str>);
        impl FrameSurface for Surface {
            type Texture = ();
            fn acquire(&mut self) -> Acquired<()> {
                self.0.push("surface acquired");
                Acquired::Ready(())
            }
            fn reconfigure(&mut self) {
                unreachable!();
            }
            fn draw(&mut self, _: ()) {
                self.0.push("presented");
            }
        }

        let h = Harness::new(Kind::Linux);
        let lock = h.tab.state.clone();
        let mut x = ui(h.tab);
        let mut surface = Surface(Vec::new());
        let frame = x.surfaces.frame(
            true,
            true,
            0,
            &mut surface,
            |surface, term, _, _| {
                surface.0.push("lock taken");
                let cursor = term.cursor().col;
                surface.0.push("prepared");
                cursor
            },
            |surface, prepared, _| {
                let (tx, rx) = mpsc::channel();
                let reader = std::thread::spawn(move || {
                    lock.with_fair(|s| {
                        s.term.advance(b"x");
                        let _ = tx.send(s.term.cursor().col);
                    })
                });
                let new_cursor = recv(&rx);
                reader.join().unwrap();
                assert_eq!(new_cursor, prepared + 1);
                surface.0.push("lock released to reader");
                present(surface)
            },
        );
        assert_eq!(frame, FrameInput::Tab(FrameOutcome::Presented));
        assert_eq!(
            surface.0,
            [
                "lock taken",
                "prepared",
                "lock released to reader",
                "surface acquired",
                "presented"
            ]
        );
    }

    #[test]
    fn window_focus_loss_releases_a_tab_dead_key_and_keeps_the_keyboard_page() {
        let h = Harness::new(Kind::Linux);
        let mut x = ui(h.tab);
        x.surfaces
            .tabs
            .as_ref()
            .unwrap()
            .state
            .with(|s| s.term.keyboard_restore(KeyLayout::UsInternational));
        x.program_stroke(0, &stroke("Quote", "'"));
        x.keyboard.menu();
        x.modifiers = ModifiersState::SHIFT;
        x.focus_lost();
        assert!(x.keyboard.page.active());
        assert!(x.modifiers.is_empty());
        x.keyboard.dismiss();
        x.program_stroke(1, &stroke("KeyE", "e"));
        assert_eq!(recv(&h.writes), b"e");
    }

    #[test]
    fn preedit_and_its_enter_send_only_the_commit_then_enter_works_again() {
        let h = Harness::new(Kind::Linux);
        let mut x = ui(h.tab);
        let enter = stroke("Enter", "Enter");
        x.ime_event(Ime::Preedit("word".into(), Some((4, 4))));
        assert_eq!(
            x.surfaces.tabs.as_ref().unwrap().preedit.as_ref(),
            Some(&("word".to_owned(), Some((4, 4))))
        );
        x.program_stroke(0, &enter);
        assert!(h.writes.try_recv().is_err());
        x.ime_event(Ime::Preedit(String::new(), None));
        x.ime_event(Ime::Commit("語".into()));
        assert_eq!(recv(&h.writes), "語".as_bytes());
        assert!(x.surfaces.tabs.as_ref().unwrap().preedit.is_none());
        x.program_stroke(1, &enter);
        assert_eq!(recv(&h.writes), b"\r");
    }

    #[test]
    fn preedit_leaves_the_tab_on_disable_switch_blur_commit_and_exit() {
        let h = Harness::new(Kind::Linux);
        let mut x = ui(h.tab);
        for edge in ["disable", "switch", "blur", "commit", "exit"] {
            x.focused = true;
            x.ime_event(Ime::Preedit("候".into(), Some((0, 3))));
            let frame = x.surfaces.frame(
                true,
                false,
                0,
                &mut (),
                |_, _, _, extras| (extras.preedit.to_owned(), extras.focused),
                |_, view, _| view,
            );
            assert_eq!(frame, FrameInput::Tab(("候".into(), false)));
            match edge {
                "disable" => {
                    x.ime_event(Ime::Disabled);
                }
                "switch" => {
                    x.switch_root();
                    x.switch_root();
                }
                "blur" => x.focus_lost(),
                "commit" => {
                    x.ime_event(Ime::Commit("定".into()));
                    assert_eq!(recv(&h.writes), "定".as_bytes());
                }
                _ => {
                    h.exit.send(xiu_pty::Ended::Exit(0)).unwrap();
                    recv(&h.wakes);
                    x.tab_wake(1);
                }
            }
            assert!(
                x.surfaces.tabs.as_ref().unwrap().preedit.is_none(),
                "{edge}"
            );
        }
        assert!(h.writes.try_recv().is_err());
    }

    #[test]
    fn a_scroll_chord_moves_the_view_and_only_admitted_input_returns_it_to_bottom() {
        use crate::tab::scroll::Motion;
        let h = Harness::new(Kind::Linux);
        let mut x = ui(h.tab);
        h.output.send(b"history\r\n".repeat(50)).unwrap();
        recv(&h.wakes);
        x.tab_wake(1);
        let mut up = stroke("ArrowUp", "ArrowUp");
        up.mods = ModifiersState::CONTROL | ModifiersState::SHIFT;
        assert_eq!(
            x.route_stroke(&up, false, false),
            TabKey::Scroll(Motion::Lines(1))
        );
        let t = x.surfaces.tabs.as_mut().unwrap();
        t.scroll(Motion::Lines(1));
        assert!(t.state.with(|s| s.scroll.anchor.is_some()));
        let mut key = stroke("KeyA", "a");
        key.text = Some("a".into());
        x.program_stroke(2, &key);
        assert_eq!(recv(&h.writes), b"a");
        let t = x.surfaces.tabs.as_mut().unwrap();
        assert!(t.state.with(|s| s.scroll.anchor.is_none()));
        t.scroll(Motion::Top);
        t.paste(3, "one\ntwo");
        assert!(t.state.with(|s| s.scroll.anchor.is_some()));
        t.answer_widget(4, menu::Action::Paste);
        assert!(t.state.with(|s| s.scroll.anchor.is_none()));
        assert_eq!(recv(&h.writes), b"one\rtwo");
    }

    #[test]
    fn a_write_failure_brings_the_notice_to_root_only_on_its_own_wake() {
        let h = Harness::new(Kind::Linux);
        drop(h.writes); // The stand-in writer returns BrokenPipe.
        let mut x = ui(h.tab);
        x.ime_event(Ime::Commit("sample".into()));
        recv(&h.wakes);
        x.tab_wake(2);
        assert_eq!(x.surfaces.front, Front::Tab);
        x.tab_wake(1);
        assert_eq!(x.surfaces.front, Front::Root);
        x.focus_lost();
        let view = x.keyboard.view(x.shell.as_ref().unwrap(), 2);
        assert_eq!(
            view.rows
                .iter()
                .filter(|r| r.text.contains("writer failed"))
                .count(),
            1
        );
    }

    #[test]
    fn a_lost_renderer_is_told_in_root_and_the_tab_keeps_its_shell_and_the_front() {
        let h = Harness::new(Kind::Linux);
        let mut x = ui(h.tab);
        let second = Duration::from_secs(1);
        // what a frame that found `x` so is followed by, and whether the renderer is started again
        let failed = |x: &mut Xiu<()>, now| {
            let (why, fault) = x.drawing_fault(None).unwrap();
            x.renderer_failed(now, why, Some(fault))
        };
        for n in 0..Rebuild::TRIES {
            x.device_lost = true;
            assert!(failed(&mut x, second * n));
            assert!(!x.device_lost && x.rebuild.due().is_some());
        }
        assert_eq!(x.surfaces.front, Front::Tab);
        x.ime_event(Ime::Commit("typed".into()));
        assert_eq!(recv(&h.writes), b"typed");
        let view = x.keyboard.view(x.shell.as_ref().unwrap(), 2);
        assert!(
            view.rows
                .iter()
                .any(|r| r.text.contains("the graphics device was lost"))
        );
        // the tries are used up: the window is to close, and says so
        x.device_lost = true;
        assert!(!failed(&mut x, second * 10));
        assert!(x.rebuild.due().is_none());
        assert!(h.closed.try_recv().is_err());
    }

    /// The library reports it of the renderer's device, as `xiu_render::errors` tests, and the window asks after each
    /// frame.
    #[test]
    fn a_graphics_error_keeps_the_tabs_and_the_seventh_in_a_row_ends_with_a_notice() {
        let h = Harness::new(Kind::Linux);
        let mut x = ui(h.tab);
        let folder = Folder::new("window");
        x.trace = folder.trace();
        assert!(x.drawing_fault(None).is_none());
        let words = "In Device::create_texture\n  Dimension X value 0 is zero";
        let failed = |x: &mut Xiu<()>, n: u32| {
            let errors = Errors::default();
            x.graphics = Some(errors.clone());
            errors.report(xiu_render::GraphicsFault::WrongCall, words);
            // A panic and a lost device that follow from it do not hide it.
            let panic = guarded(|| panic!("this panic is the test's")).err();
            x.device_lost = true;
            let (why, fault) = x.drawing_fault(panic).unwrap();
            assert_eq!(why, "a wrong graphics call");
            let again = x.renderer_failed(Duration::from_secs(n.into()), why, Some(fault));
            assert!(x.graphics.is_none() && !x.device_lost);
            again
        };
        for n in 1..=Rebuild::TRIES {
            assert!(failed(&mut x, n), "failure {n}");
            assert!(x.rebuild.due().is_some(), "started again");
            assert!(x.drawing_fault(None).is_none(), "told once");
        }
        let text = folder.text();
        assert!(text.contains("failure: a wrong graphics call\n"), "{text}");
        assert!(text.contains("In Device::create_texture Dimension X value 0 is zero"));
        // The tab goes on, and Root says what was, with the file.
        x.ime_event(Ime::Commit("typed".into()));
        assert_eq!(recv(&h.writes), b"typed");
        let view = x.keyboard.view(x.shell.as_ref().unwrap(), 2);
        let root: String = view.rows.iter().map(|r| r.text.as_str()).collect();
        assert!(
            root.contains("Drawing failed (a wrong graphics call)"),
            "{root}"
        );
        assert!(!failed(&mut x, 7), "the seventh");
        assert!(x.rebuild.due().is_none());
        let notice = x.no_longer_drawn("a wrong graphics call");
        assert!(notice.contains("its tabs are closed"), "{notice}");
        let file = folder.0.join(crate::recover::TRACE_FILE);
        assert!(notice.contains(&file.display().to_string()), "{notice}");
        assert!(h.closed.try_recv().is_err());
    }

    /// A driver can open a device and still draw nothing with it.
    #[test]
    fn a_window_that_was_never_shown_tries_the_other_backend_next() {
        use xiu_core::RenderBackend::{Gl, Vulkan};
        let mut x = empty_ui(WakeSender::new((), |_, _| true));
        x.order = vec![Vulkan, Gl];
        for (revealed, next) in [(false, Gl), (false, Vulkan), (true, Vulkan)] {
            x.revealed = revealed;
            assert!(x.renderer_failed(Duration::ZERO, "a test", None));
            assert_eq!(x.order[0], next);
        }
        assert_eq!(x.order.len(), 2);
    }

    #[test]
    fn the_memory_that_ran_out_is_told_apart_from_a_wrong_call() {
        let mut x = empty_ui(WakeSender::new((), |_, _| true));
        let errors = Errors::default();
        x.graphics = Some(errors.clone());
        errors.report(
            xiu_render::GraphicsFault::OutOfMemory,
            "Not enough memory left",
        );
        let (why, fault) = x.drawing_fault(None).unwrap();
        assert_eq!(why, "the graphics memory ran out");
        assert_eq!(fault.words.as_deref(), Some("Not enough memory left"));
    }

    /// The program of one tab prints what Xiu fails to draw: the others must not be closed over it.
    #[test]
    fn a_tab_that_fails_on_a_new_renderer_too_is_left_out_and_the_others_are_drawn() {
        let (bad, good) = (
            Harness::numbered(1, Kind::Linux),
            Harness::numbered(2, Kind::Linux),
        );
        bad.fed(b"bad");
        good.fed(b"good");
        let mut x = empty_ui(WakeSender::new((), |_, _| true));
        x.surfaces.attempted = true;
        x.surfaces.front = Front::Tab;
        for tab in [bad.tab, good.tab] {
            x.surfaces.tabs.push("shell://", "Shell");
            x.surfaces.attach(tab);
        }
        // a frame, and what draw_or_recover does with a panic in it, or an error of the graphics library
        let mut panics = false;
        let mut frame = |x: &mut Xiu<()>| {
            let errors = Errors::default();
            x.graphics = Some(errors.clone());
            panics = !panics;
            let drawn = guarded(|| {
                x.surfaces.frame(
                    true,
                    true,
                    0,
                    &mut (),
                    |_, term, _, _| {
                        let mut text = String::new();
                        term.row_text(0, 0..9, &xiu_term::select::NoSubst, &mut text);
                        if text == "bad" {
                            assert!(!panics, "this panic is the test's");
                            errors.report(xiu_render::GraphicsFault::WrongCall, "a size");
                        }
                        without_error(&errors, text)
                    },
                    |_, text, _| text,
                )
            });
            let (drawn, panic) = match drawn {
                Ok(drawn) => (Some(drawn), None),
                Err(panic) => (None, Some(panic)),
            };
            if let Some((why, fault)) = x.drawing_fault(panic) {
                assert!(x.renderer_failed(Duration::ZERO, why, Some(fault)));
                assert!(x.rebuild.take_due(Duration::from_secs(60)));
            }
            drawn
        };
        let good = || Some(FrameInput::Tab("good".to_string()));
        assert_eq!(frame(&mut x), good());
        x.select_id(1);
        assert_eq!(frame(&mut x), None);
        assert_eq!(frame(&mut x), None);
        // far more frames than there are tries
        for _ in 0..3 * Rebuild::TRIES {
            assert_eq!(frame(&mut x), Some(FrameInput::Root));
        }
        let slot = x.surfaces.tabs.current().unwrap();
        assert_eq!(slot.label().state, "not drawn");
        assert!(slot.notice().rows[0].text.contains("still runs"));
        // its program is still there, and the other tab is drawn
        x.ime_event(Ime::Commit("clear".into()));
        assert_eq!(recv(&bad.writes), b"clear");
        x.select_id(2);
        assert_eq!(frame(&mut x), good());
        // coming back is one more try, over and over, and never the end of the window
        for _ in 0..2 * Rebuild::TRIES {
            x.select_id(1);
            assert_eq!(frame(&mut x), None);
            assert_eq!(frame(&mut x), Some(FrameInput::Root));
            x.select_id(2);
        }
        x.select_id(1);
        x.surfaces.tabs.as_ref().unwrap().state.with(|s| {
            s.term.advance(b"\x1b[H\x1b[Kfine");
        });
        assert_eq!(frame(&mut x), Some(FrameInput::Tab("fine".into())));
        assert_eq!(x.surfaces.tabs.current().unwrap().label().state, "running");
        // drawn once, it is no suspect any more: the next failure can be the renderer's again
        x.surfaces.tabs.as_ref().unwrap().state.with(|s| {
            s.term.advance(b"\x1b[H\x1b[Kbad");
        });
        assert_eq!(frame(&mut x), None);
        assert_eq!(x.surfaces.tabs.current().unwrap().label().state, "running");
        assert!(bad.closed.try_recv().is_err() && x.exit_code == 0);
    }

    #[test]
    fn a_renderer_that_panics_as_it_is_resized_costs_the_renderer_alone() {
        let mut fault = None;
        let mut size = 1;
        on_renderer(&mut size, &mut fault, |s| *s = 2);
        assert_eq!((size, &fault), (2, &None));
        let line = line!() + 2;
        on_renderer(&mut size, &mut fault, |_| {
            panic!("this panic is the test's")
        });
        on_renderer(&mut size, &mut fault, |_| panic!("the one before is why"));
        on_renderer(&mut size, &mut fault, |s| *s = 3);
        // a call that goes well does not take the failure back
        let place = format!("crates/xiu-app/src/window.rs:{line}");
        assert_eq!(fault.as_ref().unwrap().place, place);
        // and starting it again takes all of them back
        let mut x = empty_ui(WakeSender::new((), |_, _| true));
        (x.renderer_fault, x.surface_lost, x.device_lost) = (fault, true, true);
        for _ in 0..=xiu_core::frame::MAX_MISSES_IN_A_ROW {
            x.misses
                .after(FrameOutcome::Missed(xiu_core::frame::Retry::Lost));
        }
        let (why, fault) = x.drawing_fault(None).unwrap();
        assert_eq!(
            (why, &fault.place),
            ("an internal error while the window changed", &place)
        );
        assert!(x.renderer_failed(Duration::ZERO, why, Some(fault)));
        assert!(x.drawing_fault(None).is_none() && !x.surface_lost && !x.device_lost);
        assert_eq!(x.misses.in_a_row(), 0);
    }

    #[test]
    fn a_tab_that_fails_behind_another_says_why_and_takes_nothing_from_the_front() {
        let (back, front) = (
            Harness::numbered(1, Kind::Linux),
            Harness::numbered(2, Kind::Linux),
        );
        drop(back.writes); // The stand-in writer returns BrokenPipe.
        let mut x = empty_ui(WakeSender::new((), |_, _| true));
        x.surfaces.attempted = true;
        x.surfaces.front = Front::Tab;
        for tab in [back.tab, front.tab] {
            x.surfaces.tabs.push("shell://", "Shell");
            x.surfaces.attach(tab);
        }
        x.surfaces.get_mut(1).unwrap().session.key(b"typed");
        recv(&back.wakes);
        x.tab_wake(1);
        assert_eq!((x.surfaces.front, x.surfaces.active_id()), (Front::Tab, 2));
        assert_eq!(x.surfaces.tabs.as_ref().unwrap().status(), None);
        x.ime_event(Ime::Commit("on".into()));
        assert_eq!(recv(&front.writes), b"on");
        x.select_id(1);
        let tab = x.surfaces.tabs.as_ref().unwrap();
        assert_eq!(
            tab.status(),
            Some("writer failed: this tab takes no more input")
        );
        x.select_id(ROOT);
        let view = x.keyboard.view(x.shell.as_ref().unwrap(), 2);
        let told = |r: &&xiu_core::shell::ViewRow| {
            r.text.contains("Tab 1: the test shell tab's writer failed")
        };
        assert_eq!(view.rows.iter().filter(told).count(), 1);
    }

    #[test]
    fn a_crash_closes_every_tab_before_it_is_told() {
        let h = Harness::new(Kind::Linux);
        let mut x = ui(h.tab);
        let folder = Folder::new("crash");
        x.trace = folder.trace();
        let fault = guarded(|| panic!("a word of the screen")).unwrap_err();
        let place = fault.place.clone();
        let text = x.crashed(fault);
        assert!(text.contains("its tabs were closed"));
        let file = folder.0.join(crate::recover::TRACE_FILE);
        assert!(text.contains(&place) && text.contains(&file.display().to_string()));
        assert!(folder.text().contains(&place) && !folder.text().contains("a word"));
        recv(&h.closed);
        assert_eq!(x.exit_code, EXIT_FAULT);
        assert_eq!(h.forced.load(std::sync::atomic::Ordering::SeqCst), 0);
    }

    #[test]
    fn a_transferred_composition_cannot_commit_into_root() {
        let h = Harness::new(Kind::Linux);
        let mut x = ui(h.tab);
        x.ime_event(Ime::Preedit("old".into(), None));
        x.tell_in_root(&["notice".into()]);
        x.ime_event(Ime::Preedit(String::new(), None));
        x.ime_event(Ime::Commit("old".into()));
        assert_eq!(x.shell.as_ref().unwrap().input().0, "");
        x.ime_event(Ime::Preedit("new".into(), None));
        x.ime_event(Ime::Commit("new".into()));
        assert_eq!(x.shell.as_ref().unwrap().input().0, "new");
    }

    #[test]
    fn a_refused_paste_cannot_repeat_into_the_line_shell() {
        let h = Harness::new(Kind::Linux);
        let mut x = ui(h.tab);
        let mut insert = stroke("Insert", "Insert");
        insert.mods = ModifiersState::SHIFT;
        assert_eq!(x.route_stroke(&insert, false, false), TabKey::Paste);
        x.paste_in_tab(0, "exit\n");
        assert_eq!(x.surfaces.front, Front::Tab);
        assert!(x.surfaces.widget().is_some());
        insert.repeat = true;
        assert_eq!(x.route_stroke(&insert, false, false), TabKey::Consumed);
        insert.repeat = false;
        insert.pressed = false;
        assert_eq!(x.route_stroke(&insert, false, false), TabKey::Consumed);
        insert.pressed = true;
        assert_eq!(x.route_stroke(&insert, false, false), TabKey::Paste);
    }

    #[test]
    fn repeated_titles_do_not_call_the_window() {
        let mut last = APP_TITLE.to_string();
        let mut calls = vec![];
        for name in [APP_TITLE, "one", "one", "two"] {
            change_title(&mut last, name.into(), |value| calls.push(value.to_owned()));
        }
        assert_eq!(calls, ["one", "two"]);
    }

    #[test]
    fn a_close_failure_over_root_reveals_the_tabs_notice_once_even_when_hidden() {
        for on_worker_wake in [false, true] {
            let h = Harness::new(Kind::Linux);
            let mut x = ui(h.tab);
            x.switch_root();
            assert_eq!(x.surfaces.front, Front::Root);
            x.shell.as_mut().unwrap().set_overlay(false);
            let tab = x.surfaces.tabs.as_mut().unwrap();
            *h.running.lock().unwrap() = None;
            tab.request_close(0, CloseTarget::Window);
            assert_eq!(x.surfaces.owner(), Some(Owner::Window));
            x.surfaces
                .tabs
                .as_mut()
                .unwrap()
                .show_close_error("The tab could not close.".into());
            if on_worker_wake {
                x.tab_wake(1);
            } else {
                // Both the X and the widget answer redraw via sync_surfaces.
                x.sync_surfaces();
            }
            assert!(!x.shown());
            assert_eq!(x.surfaces.front, Front::Tab);
            assert_eq!(x.surfaces.owner(), Some(Owner::Tab));
            assert_eq!(
                x.route_stroke(&stroke("Enter", "Enter"), false, false),
                TabKey::Widget
            );
            x.switch_root();
            x.sync_surfaces();
            assert_eq!(x.surfaces.front, Front::Root);
            assert!(x.surfaces.owner().is_none());
        }
    }

    #[test]
    fn a_dismissed_widget_owns_every_held_key_until_its_physical_release() {
        let h = Harness::new(Kind::Linux);
        let mut x = ui(h.tab);
        for menu in [false, true] {
            if menu {
                x.open_menu();
            } else {
                x.paste_in_tab(0, "one\ntwo");
            }
            let mut held = vec![stroke("KeyA", "a"), stroke("ArrowDown", "ArrowDown")];
            for key in &held {
                assert_eq!(x.route_stroke(key, false, false), TabKey::Widget);
                assert_eq!(x.surfaces.widget_key(key, 0, None), MenuOutcome::Stay);
            }
            held[1].repeat = true;
            assert_eq!(x.route_stroke(&held[1], false, false), TabKey::Widget);
            assert_eq!(x.surfaces.widget_key(&held[1], 0, None), MenuOutcome::Stay);
            if menu {
                let escape = stroke("Escape", "Escape");
                assert_eq!(x.route_stroke(&escape, false, false), TabKey::Widget);
                let outcome = x.surfaces.widget_key(&escape, 0, None);
                x.answer_widget(1, outcome);
                held.push(escape);
            } else {
                // The pointer's Cancel has no keyboard release of its own.
                x.answer_widget(1, MenuOutcome::Activate(menu::Action::Cancel));
            }
            assert!(x.surfaces.owner().is_none());
            for mut key in held {
                key.repeat = true;
                assert_eq!(x.route_stroke(&key, false, false), TabKey::Consumed);
                key.repeat = false;
                key.pressed = false;
                assert_eq!(x.route_stroke(&key, false, false), TabKey::Consumed);
                key.pressed = true;
                assert_eq!(x.route_stroke(&key, false, false), TabKey::Program);
            }
        }
        assert!(h.writes.try_recv().is_err());
    }

    #[test]
    fn a_hidden_paste_question_takes_enter_and_releases_no_program_keys() {
        let h = Harness::new(Kind::Linux);
        let mut x = ui(h.tab);
        x.paste_in_tab(0, "alpha\nbeta");
        x.shell.as_mut().unwrap().set_overlay(false);
        x.focus_lost();
        let enter = stroke("Enter", "Enter");
        assert_eq!(x.route_stroke(&enter, true, false), TabKey::Widget);
        assert_eq!(x.ime_event(Ime::Commit("x".into())), Effect::None);
        let answer = x.surfaces.widget_key(&enter, 0, None);
        assert_eq!(answer, MenuOutcome::Activate(menu::Action::Cancel));
        x.answer_widget(2, answer);
        assert!(x.surfaces.owner().is_none());
        assert!(h.writes.try_recv().is_err());
        assert_eq!(x.surfaces.front, Front::Tab);
    }

    #[test]
    fn overlay_switch_close_and_paste_chords_follow_the_questions_scope() {
        let h = Harness::new(Kind::Linux);
        *h.running.lock().unwrap() = None;
        let mut x = ui(h.tab);
        let chord = |code, name, mods| Stroke {
            mods,
            ..stroke(code, name)
        };
        let ctrl = ModifiersState::CONTROL;
        let both = ctrl | ModifiersState::SHIFT;
        let overlay = chord("Backquote", "`", both);
        let switch = chord("Tab", "Tab", ctrl);
        let prev = chord("Tab", "Tab", both);
        let close = chord("KeyW", "W", both);
        let paste = chord("KeyV", "V", both);
        let other = stroke("KeyA", "a");
        x.paste_in_tab(0, "old\nline");
        assert_eq!(x.route_stroke(&paste, false, false), TabKey::Paste);
        x.paste_in_tab(1, "replacement\nline");
        assert!(
            x.surfaces
                .widget()
                .unwrap()
                .title_lines
                .iter()
                .any(|l| l == "replacement")
        );
        for scope in [Owner::Tab, Owner::Window] {
            let target = if scope == Owner::Tab {
                CloseTarget::Tab
            } else {
                CloseTarget::Window
            };
            let t = x.surfaces.tabs.as_mut().unwrap();
            t.request_close(2, target);
            let question = t.widget.clone().unwrap();
            t.request_close(3, CloseTarget::Tab);
            assert_eq!(t.widget.as_ref(), Some(&question));
            assert_eq!(x.surfaces.owner(), Some(scope));
            for (key, want) in [
                (&overlay, TabKey::Toggle),
                (&prev, TabKey::Switch),
                (&switch, TabKey::Switch),
                (&close, TabKey::Close),
                (&paste, TabKey::Widget),
                (&other, TabKey::Widget),
            ] {
                assert_eq!(x.route_stroke(key, true, false), want);
            }
            x.switch_root();
            assert_eq!(
                x.surfaces.owner(),
                (scope == Owner::Window).then_some(scope)
            );
            x.switch_root();
            assert_eq!(x.surfaces.owner(), Some(scope));
        }
        x.answer_widget(4, MenuOutcome::Activate(menu::Action::Cancel));
        let plain = || Menu::new(menu::Identity::Menu, vec![], vec![], 0);
        x.surfaces.menu = Some(plain());
        assert_eq!(x.route_stroke(&paste, false, false), TabKey::Widget);
        x.switch_root();
        assert!(x.surfaces.menu.is_none());
        x.surfaces.menu = Some(plain());
        x.focus_lost();
        assert!(x.surfaces.menu.is_some());
        x.surfaces.menu = None;
        assert!(h.writes.try_recv().is_err());
        assert_eq!(h.forced.load(std::sync::atomic::Ordering::SeqCst), 0);
        x.surfaces.remove_tab(1);
        x.surfaces.menu = Some(plain());
        // Without any tab the console is still there to go to.
        assert_eq!(x.route_stroke(&switch, false, false), TabKey::Switch);
    }

    #[test]
    fn a_keyboard_grant_needs_the_current_question_drawn_in_full() {
        let h = Harness::new(Kind::Linux);
        let mut x = ui(h.tab);
        let request = |x: &mut Xiu<()>, op: &str| {
            h.output
                .send(format!("\x1b]20463;xiu-keyboard;1;{op}\x07").into_bytes())
                .unwrap();
            recv(&h.wakes);
            x.tab_wake(1);
            let menu = x.surfaces.widget().unwrap();
            assert_eq!(
                menu.identity,
                menu::Identity::Reserved(menu::Reserved::Keyboard)
            );
            assert_eq!(menu.items[menu.focus].action, menu::Action::Cancel);
        };
        let draw = |x: &mut Xiu<()>, viewport| {
            let layout = menu::layout(
                x.surfaces.widget().unwrap(),
                viewport,
                xiu_core::grid::CellSize {
                    width: 8,
                    height: 16,
                },
                1.0,
                menu::Anchor::Center,
                |_| 1,
            );
            x.widget_pointer.presented(&x.surfaces, Some(layout));
        };
        let allow = MenuOutcome::Activate(menu::Action::AllowKeyboard);
        request(&mut x, "scan");
        x.answer_widget(1, allow);
        assert!(x.surfaces.widget().is_some());
        draw(&mut x, (80, 40));
        x.answer_widget(2, allow);
        assert!(x.surfaces.widget().is_some());
        draw(&mut x, (480, 240));
        // A replacement with the same words needs its own presented frame.
        let up = stroke("ArrowUp", "ArrowUp");
        assert_eq!(x.route_stroke(&up, false, false), TabKey::Widget);
        assert_eq!(x.surfaces.widget_key(&up, 0, None), MenuOutcome::Stay);
        request(&mut x, "scan");
        let repeated = Stroke { repeat: true, ..up };
        assert_eq!(x.route_stroke(&repeated, false, false), TabKey::Consumed);
        let released = Stroke {
            repeat: false,
            pressed: false,
            ..repeated
        };
        assert_eq!(x.route_stroke(&released, false, false), TabKey::Consumed);
        x.answer_widget(3, allow);
        assert!(x.surfaces.widget().is_some());
        draw(&mut x, (480, 240));
        request(&mut x, "set;german");
        x.answer_widget(3, allow);
        assert_eq!(x.key_state(3).0, KeyLayout::System);
        assert!(h.writes.try_recv().is_err());
        draw(&mut x, (480, 240));
        let enter = stroke("Enter", "Enter");
        let decline = x.surfaces.widget_key(&enter, 0, None);
        assert_eq!(decline, MenuOutcome::Activate(menu::Action::Cancel));
        x.answer_widget(4, decline);
        assert!(recv(&h.writes).starts_with(b"#xiu-keyboard-v1 error "));
        assert_eq!(x.key_state(4).0, KeyLayout::System);

        x.open_find();
        assert!(x.surfaces.find.is_some());
        request(&mut x, "scan");
        assert!(!x.key_state(5).1);
        draw(&mut x, (480, 240));
        assert_eq!(
            x.surfaces
                .widget_key(&stroke("ArrowUp", "ArrowUp"), 0, None),
            MenuOutcome::Stay
        );
        assert_eq!(x.route_stroke(&enter, false, false), TabKey::Widget);
        let selected = x.surfaces.widget_key(&enter, 0, None);
        assert_eq!(selected, allow);
        x.answer_widget(5, selected);
        assert!(recv(&h.writes).starts_with(b"#xiu-keyboard-v1 scan "));
        assert!(x.key_state(6).1);
        x.ask_address();
        assert!(x.surfaces.address.is_none());
        assert!(x.surfaces.find.is_none());
        x.terminal_menu(6, (48., 72.), None);
        let menu = x.surfaces.menu.as_ref().unwrap();
        assert!(
            menu.items
                .iter()
                .any(|i| i.action == menu::Action::Find && i.enabled.is_err())
        );
        x.answer_widget(6, MenuOutcome::Activate(menu::Action::Find));
        assert!(x.surfaces.find.is_none());
        let release = Stroke {
            pressed: false,
            ..enter
        };
        assert_eq!(x.route_stroke(&release, true, false), TabKey::Consumed);
        assert!(h.writes.try_recv().is_err());
    }

    #[test]
    fn a_click_consents_only_to_the_paste_visible_when_the_press_began() {
        use winit::event::{DeviceId, ElementState, MouseButton};
        let h = Harness::new(Kind::Linux);
        let mut x = ui(h.tab);
        x.paste_in_tab(0, "old\nline");
        let layout = menu::layout(
            x.surfaces.widget().unwrap(),
            (400, 264),
            xiu_core::grid::CellSize {
                width: 8,
                height: 16,
            },
            1.0,
            menu::Anchor::Center,
            |c| xiu_term::width::Widths::default().width(c),
        );
        let row = layout.rows[0];
        x.widget_pointer.point = Some((row.x as f64 + 1., row.y as f64 + 1.));
        x.widget_pointer
            .presented(&x.surfaces, Some(layout.clone()));
        let click = |x: &mut Xiu<()>, state| {
            x.widget_pointer.event(
                &mut x.surfaces,
                x.pointer.layout(),
                &WindowEvent::MouseInput {
                    device_id: DeviceId::dummy(),
                    button: MouseButton::Left,
                    state,
                },
            )
        };
        assert_eq!(
            click(&mut x, ElementState::Pressed),
            Some(MenuOutcome::Stay)
        );
        x.paste_in_tab(1, "new\nline");
        x.widget_pointer.presented(&x.surfaces, Some(layout));
        assert_eq!(
            click(&mut x, ElementState::Released),
            Some(MenuOutcome::Stay)
        );
        assert_eq!(
            click(&mut x, ElementState::Pressed),
            Some(MenuOutcome::Stay)
        );
        let pick = click(&mut x, ElementState::Released).unwrap();
        assert_eq!(pick, MenuOutcome::Activate(menu::Action::Paste));
        x.answer_widget(2, pick);
        assert_eq!(recv(&h.writes), b"new\rline");
    }

    #[test]
    fn hiding_transfers_input_to_root_but_the_tab_keeps_its_new_grid() {
        let h = Harness::new(Kind::Linux);
        let mut x = ui(h.tab);
        let key = stroke("KeyA", "a");
        x.shell.as_mut().unwrap().set_overlay(false);
        x.sync_surfaces();
        x.resize_tab(Some(Size::cells(59, 12).into()));
        let tab = x.surfaces.tabs.as_ref().unwrap();
        tab.state.with(|s| {
            assert_eq!((s.term.cols(), s.term.rows()), (59, 12));
            assert!(s.term.pty_key(1, &key.raw()).is_empty());
        });
        x.shell.as_mut().unwrap().set_overlay(true);
        x.sync_surfaces();
        assert_eq!(
            x.surfaces
                .tabs
                .as_ref()
                .unwrap()
                .state
                .with(|s| s.term.pty_key(2, &key.raw())),
            b"a"
        );
    }
}
