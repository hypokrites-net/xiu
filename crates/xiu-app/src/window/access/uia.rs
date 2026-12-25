//! Windows' UI Automation on the tree. Windows asks from any thread. Every answer comes from the
//! last published tree, and what is asked for goes to the event loop as an action: nothing here
//! waits for a frame. A node that has gone answers so.
use super::passage::{Passage, Unit};
use super::tree::{Action, Allows, Area, Change, Draft, Id, Node, RangeOp, Role, Source, Tree};
use super::uia_map::{self as map, Pattern, Signal, Value, id};
use super::{Key, Link, Refused};
use crate::tab::access::Event;
use crate::tab::scroll::Motion;
use std::ops::Range;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use windows_sys::Win32::Foundation::{E_FAIL, E_INVALIDARG};
use windows_sys::Win32::UI::Accessibility as win;
use windows_sys::core::HRESULT;
use xiu_core::controls::Symbol;

mod com;
#[cfg(test)]
mod tests;
use com::{Answer, Foreign};

const GONE: HRESULT = win::UIA_E_ELEMENTNOTAVAILABLE as HRESULT;
const DISABLED: HRESULT = win::UIA_E_ELEMENTNOTENABLED as HRESULT;
const INVALID_OPERATION: HRESULT = win::UIA_E_INVALIDOPERATION as HRESULT;
const NOT_SUPPORTED: HRESULT = win::UIA_E_NOTSUPPORTED as HRESULT;
/// In this process, and asked from any thread.
const OPTIONS: i32 = win::ProviderOptions_ServerSideProvider;
const NO_SCROLL: f64 = win::UIA_ScrollPatternNoScroll;
const READY: i32 = win::WindowInteractionState_ReadyForUserInteraction;

/// The window's side that only Windows knows, and where events go.
trait System: Send + Sync {
    /// The upper left corner of the client area on the screen, while there is a window.
    fn origin(&self) -> Option<(f64, f64)>;
    /// Its WindowVisualState.
    fn state(&self) -> i32;
    /// Windows' own provider for the window.
    fn host(&self) -> Answer<Foreign>;
    fn listening(&self) -> bool;
    fn raise(&self, element: Element, signal: Signal);
}

struct Server {
    link: Link,
    system: Box<dyn System>,
    asked: AtomicBool,
    /// The window has gone. What Windows still holds of it answers nothing any more.
    closed: AtomicBool,
}

impl Server {
    /// The root for a question to the window. The first one brings the tree about.
    fn answer(self: &Arc<Self>) -> Element {
        self.asked.store(true, Ordering::Relaxed);
        self.link.connect();
        self.element(None)
    }

    fn was_asked(&self) -> bool {
        self.asked.load(Ordering::Relaxed)
    }

    fn element(self: &Arc<Self>, id: Option<Id>) -> Element {
        Element {
            server: self.clone(),
            id,
        }
    }
}

/// Raises the events of each frame. It belongs to the window, and with it the hook goes.
pub(super) struct Teller {
    server: Arc<Server>,
    /// The tree that was last told of. None while nobody listens.
    told: Option<Arc<Tree>>,
    _hook: Option<com::Hook>,
}

impl Teller {
    pub fn hook(window: &Arc<winit::window::Window>, link: Link) -> Option<Self> {
        let hook = com::hook(window, |system| Arc::new(Server::new(link, system)))?;
        Some(Self {
            server: hook.server().clone(),
            told: None,
            _hook: Some(hook),
        })
    }

    pub fn tell(&mut self, tree: Arc<Tree>, changes: &[Change], events: &[Event]) {
        // UiaClientsAreListening loads UIAutomationCore. Wait for the first
        // WM_GETOBJECT (or a test's first question) so a quiet start does not.
        if !self.server.was_asked() || !self.server.system.listening() {
            self.told = None;
            return;
        }
        for signal in map::signals(self.told.as_deref(), &tree, changes, events) {
            let (Signal::Event(node, _)
            | Signal::Structure(node, _)
            | Signal::Property { node, .. }
            | Signal::Say { node, .. }) = &signal;
            let node = (*node != tree.root().id).then_some(*node);
            self.server.system.raise(self.server.element(node), signal);
        }
        self.told = Some(tree);
    }
}

impl Drop for Teller {
    fn drop(&mut self) {
        self.server.closed.store(true, Ordering::Release);
    }
}

impl Server {
    fn new(link: Link, system: Box<dyn System>) -> Self {
        Self {
            link,
            system,
            asked: AtomicBool::new(false),
            closed: AtomicBool::new(false),
        }
    }
}

/// A node of the tree by its id, looked up again for every question. None is the window, which
/// is there before its first tree.
#[derive(Clone)]
struct Element {
    server: Arc<Server>,
    id: Option<Id>,
}

/// What the window says until its first frame with a tree.
fn blank() -> Arc<Tree> {
    let mut draft = Draft::default();
    draft.add(None, Key::Window, Node::new(Role::Window, ""));
    Arc::new(draft.build(|_| 0))
}

impl Element {
    fn is_root(&self) -> bool {
        self.id.is_none()
    }

    fn same(&self, other: &Self) -> bool {
        self.id == other.id && Arc::ptr_eq(&self.server, &other.server)
    }

    fn node<R>(&self, answer: impl FnOnce(&Tree, &Node) -> Answer<R>) -> Answer<R> {
        let tree = match self.server.link.tree() {
            Some(tree) => tree,
            None if self.is_root() && !self.server.closed.load(Ordering::Acquire) => blank(),
            None => return Err(GONE),
        };
        let id = self.id.unwrap_or(tree.root().id);
        answer(&tree, tree.get(id).ok_or(GONE)?)
    }

    fn of(&self, tree: &Tree, id: Id) -> Self {
        self.server.element((id != tree.root().id).then_some(id))
    }

    fn ask(&self, action: Action) -> Answer<()> {
        let (id, disabled) = self.node(|_, n| Ok((n.id, n.state.disabled)))?;
        self.server.link.ask(id, action).map_err(|why| match why {
            Refused::Gone => GONE,
            Refused::NotOffered if disabled => DISABLED,
            Refused::NotOffered => INVALID_OPERATION,
            Refused::TooLong => E_INVALIDARG,
            Refused::Busy => E_FAIL,
        })
    }

    fn pattern(&self, id: i32) -> Answer<Option<Pattern>> {
        let pattern = Pattern::of(id);
        self.node(|tree, n| Ok(pattern.filter(|p| map::offers(tree, n, *p))))
    }

    fn property(&self, id: i32) -> Answer<Option<Value>> {
        self.node(|tree, n| Ok(map::property(tree, n, id)))
    }

    fn host(&self) -> Answer<Foreign> {
        if self.is_root() {
            self.server.system.host()
        } else {
            Ok(Foreign::NONE)
        }
    }

    fn navigate(&self, direction: i32) -> Answer<Option<Self>> {
        self.node(|tree, n| {
            let beside = |by: isize| {
                let all = &map::parent(tree, n)?.children;
                let at = all.iter().position(|id| *id == n.id)?;
                all.get(at.checked_add_signed(by)?).copied()
            };
            let to = match direction {
                win::NavigateDirection_Parent => n.parent,
                win::NavigateDirection_NextSibling => beside(1),
                win::NavigateDirection_PreviousSibling => beside(-1),
                win::NavigateDirection_FirstChild => n.children.first().copied(),
                win::NavigateDirection_LastChild => n.children.last().copied(),
                _ => return Err(E_INVALIDARG),
            };
            Ok(to.map(|id| self.of(tree, id)))
        })
    }

    /// None for the window: there its handle is the name.
    fn runtime_id(&self) -> Answer<Option<Vec<i32>>> {
        self.node(|_, _| {
            Ok(self
                .id
                .map(|id| vec![win::UiaAppendRuntimeId as i32, (id >> 32) as i32, id as i32]))
        })
    }

    /// Empty for what is not in sight.
    fn bounds(&self) -> Answer<Area> {
        let area = self.node(|_, n| Ok(n.area))?;
        area.map_or(Ok(((0., 0.), (0., 0.))), |area| self.on_screen(area))
    }

    fn on_screen(&self, ((left, top), (right, bottom)): Area) -> Answer<Area> {
        let (x, y) = self.server.system.origin().ok_or(GONE)?;
        Ok(((left + x, top + y), (right + x, bottom + y)))
    }

    fn in_window(&self, (x, y): (f64, f64)) -> Answer<(f64, f64)> {
        let (left, top) = self.server.system.origin().ok_or(GONE)?;
        Ok((x - left, y - top))
    }

    fn set_focus(&self) -> Answer<()> {
        if self.node(|tree, n| Ok(tree.focus == Some(n.id)))? {
            return Ok(());
        }
        self.ask(Action::Focus)
    }

    fn root(&self) -> Answer<Self> {
        self.node(|_, _| Ok(self.server.element(None)))
    }

    fn at_point(&self, point: (f64, f64)) -> Answer<Option<Self>> {
        let point = self.in_window(point)?;
        self.node(|tree, _| Ok(tree.hit(point).map(|id| self.of(tree, id))))
    }

    /// None while the window itself has the keys, or another one.
    fn focused(&self) -> Answer<Option<Self>> {
        self.node(|tree, _| {
            let inside = tree.focus.filter(|id| *id != tree.root().id);
            Ok(inside.map(|id| self.of(tree, id)))
        })
    }

    fn press(&self) -> Answer<()> {
        self.ask(Action::Press)
    }

    fn toggle_state(&self) -> Answer<i32> {
        self.node(|_, n| n.state.checked.map(i32::from).ok_or(NOT_SUPPORTED))
    }

    fn set_value(&self, text: String) -> Answer<()> {
        self.ask(Action::SetValue(text))
    }

    fn value(&self) -> Answer<String> {
        self.node(|_, n| map::value(n).map(str::to_owned).ok_or(NOT_SUPPORTED))
    }

    fn read_only(&self) -> Answer<bool> {
        self.node(|_, n| Ok(!n.allows.has(Allows::SET_VALUE)))
    }

    fn selected(&self) -> Answer<Vec<Self>> {
        self.node(|tree, n| {
            let all = map::selected(tree, n);
            Ok(all.into_iter().map(|id| self.of(tree, id)).collect())
        })
    }

    fn is_selected(&self) -> Answer<bool> {
        self.node(|_, n| n.state.selected.ok_or(NOT_SUPPORTED))
    }

    fn select(&self) -> Answer<()> {
        self.ask(Action::Select)
    }

    /// One at a time: the one that is selected may be added, and no other.
    fn add_to_selection(&self) -> Answer<()> {
        if self.is_selected()? {
            return Ok(());
        }
        Err(INVALID_OPERATION)
    }

    fn container(&self) -> Answer<Option<Self>> {
        self.node(|tree, n| {
            let of = map::parent(tree, n).filter(|p| map::offers(tree, p, Pattern::Selection));
            Ok(of.map(|p| self.of(tree, p.id)))
        })
    }

    fn scroll(&self, across: i32, down: i32) -> Answer<()> {
        if across != win::ScrollAmount_NoAmount {
            return Err(INVALID_OPERATION);
        }
        self.ask(Action::Scroll(match down {
            win::ScrollAmount_NoAmount => return self.node(|_, _| Ok(())),
            win::ScrollAmount_LargeDecrement => Motion::PageUp,
            win::ScrollAmount_LargeIncrement => Motion::PageDown,
            win::ScrollAmount_SmallDecrement => Motion::Lines(1),
            win::ScrollAmount_SmallIncrement => Motion::Lines(-1),
            _ => return Err(E_INVALIDARG),
        }))
    }

    fn scroll_to(&self, across: f64, down: f64) -> Answer<()> {
        if across != NO_SCROLL {
            return Err(INVALID_OPERATION);
        }
        if down == NO_SCROLL {
            return self.node(|_, _| Ok(()));
        }
        if !(0. ..=100.).contains(&down) {
            return Err(E_INVALIDARG);
        }
        let motion = if down == 0. {
            Motion::Top
        } else if down == 100. {
            Motion::Bottom
        } else {
            let reach = self.node(|_, n| {
                let reach = n.text.as_ref().and_then(|t| t.reach);
                reach.ok_or(INVALID_OPERATION)
            })?;
            let wanted = (down / 100. * (reach.total - reach.shown) as f64).round();
            Motion::Lines(reach.first as isize - wanted as isize)
        };
        self.ask(Action::Scroll(motion))
    }

    /// How far down in percent, and how much of everything is in sight.
    fn scrolled(&self) -> Answer<(f64, f64)> {
        self.node(|_, n| {
            if !n.allows.has(Allows::SCROLL) {
                return Ok((NO_SCROLL, 100.));
            }
            let reach = n.text.as_ref().and_then(|t| t.reach);
            let reach = reach.ok_or(NOT_SUPPORTED)?;
            let percent = |part: u64, of: u64| part as f64 * 100. / of.max(1) as f64;
            Ok((
                percent(reach.first, reach.total - reach.shown),
                percent(reach.shown, reach.total),
            ))
        })
    }

    fn scrolls(&self) -> Answer<bool> {
        self.node(|_, n| Ok(n.allows.has(Allows::SCROLL)))
    }

    /// The window's own button, for the window itself. A dialog has none.
    fn control(&self, symbol: Symbol) -> Answer<Self> {
        if !self.is_root() {
            return Err(INVALID_OPERATION);
        }
        self.node(|tree, _| {
            let button = map::control(tree, symbol).ok_or(INVALID_OPERATION)?;
            Ok(self.of(tree, button.id))
        })
    }

    fn can(&self, symbol: Symbol) -> Answer<bool> {
        self.node(|tree, _| {
            let button = map::control(tree, symbol).filter(|_| self.is_root());
            Ok(button.is_some_and(|n| n.allows.has(Allows::PRESS)))
        })
    }

    fn can_maximise(&self) -> Answer<bool> {
        self.can(Symbol::Square)
    }

    fn can_minimise(&self) -> Answer<bool> {
        self.can(Symbol::Triangle)
    }

    fn close_window(&self) -> Answer<()> {
        self.control(Symbol::Cross)?.press()
    }

    fn is_modal(&self) -> Answer<bool> {
        self.node(|_, n| Ok(n.state.modal))
    }

    fn window_state(&self) -> Answer<i32> {
        self.node(|_, _| Ok(()))?;
        Ok(if self.is_root() {
            self.server.system.state()
        } else {
            win::WindowVisualState_Normal
        })
    }

    fn set_window_state(&self, state: i32) -> Answer<()> {
        use win::{
            WindowVisualState_Maximized as LARGE, WindowVisualState_Minimized as SMALL,
            WindowVisualState_Normal as NORMAL,
        };
        if ![NORMAL, LARGE, SMALL].contains(&state) {
            return Err(E_INVALIDARG);
        }
        let is = self.window_state()?;
        if is == state {
            return Ok(());
        }
        match (is, state) {
            // It comes back as what it was before.
            (SMALL, _) => self.ask(Action::Focus),
            (_, SMALL) => self.control(Symbol::Triangle)?.press(),
            _ => self.control(Symbol::Square)?.press(),
        }
    }

    fn text<R>(&self, answer: impl FnOnce(&Tree, &Node, &Passage) -> Answer<R>) -> Answer<R> {
        self.node(|tree, n| answer(tree, n, &Passage::of(n).ok_or(GONE)?))
    }

    fn span(&self, p: &Passage, at: Range<usize>) -> Span {
        Span {
            of: self.clone(),
            at: Mutex::new((at, p.source())),
        }
    }

    fn text_selection(&self) -> Answer<Vec<Span>> {
        self.text(|_, _, p| Ok(p.selection().into_iter().map(|r| self.span(p, r)).collect()))
    }

    fn text_selects(&self) -> Answer<i32> {
        self.text(|_, n, _| {
            Ok(if n.allows.has(Allows::RANGE) {
                win::SupportedTextSelection_Single
            } else {
                win::SupportedTextSelection_None
            })
        })
    }

    fn visible_text(&self) -> Answer<Vec<Span>> {
        self.text(|_, n, p| {
            if n.line.is_none() {
                return Ok(vec![self.span(p, 0..p.len)]);
            }
            Ok(match (n.glyphs.first(), n.glyphs.last()) {
                (Some((first, _)), Some((last, _))) => vec![self.span(p, first.start..last.end)],
                _ => Vec::new(),
            })
        })
    }

    fn whole_text(&self) -> Answer<Span> {
        self.text(|_, _, p| Ok(self.span(p, 0..p.len)))
    }

    fn text_at(&self, point: (f64, f64)) -> Answer<Span> {
        let point = self.in_window(point)?;
        self.text(|_, _, p| {
            let at = p.at(point);
            Ok(self.span(p, at..at))
        })
    }

    fn text_of_child(&self, child: &Self) -> Answer<Span> {
        self.text(|tree, n, p| {
            let inside = child.id.filter(|id| n.children.contains(id));
            let child = inside.and_then(|id| tree.get(id)).ok_or(E_INVALIDARG)?;
            Ok(self.span(p, child.area.map_or(0..0, |area| p.within(area))))
        })
    }

    /// Whether the keys go there, and the place.
    fn caret(&self) -> Answer<(bool, Option<Span>)> {
        self.text(|tree, n, p| {
            let caret = p.caret.map(|at| self.span(p, at..at));
            Ok((tree.focus == Some(n.id), caret))
        })
    }
}

/// A range of an element's text. It keeps its place when the text changes, and ends where the
/// text does.
struct Span {
    of: Element,
    at: Mutex<(Range<usize>, Source)>,
}

impl Clone for Span {
    fn clone(&self) -> Self {
        Self {
            of: self.of.clone(),
            at: Mutex::new(self.position()),
        }
    }
}

fn unit(unit: i32) -> Answer<Unit> {
    Ok(match unit {
        win::TextUnit_Character => Unit::Character,
        win::TextUnit_Word => Unit::Word,
        win::TextUnit_Line => Unit::Line,
        win::TextUnit_Paragraph => Unit::Paragraph,
        win::TextUnit_Format | win::TextUnit_Page | win::TextUnit_Document => Unit::Document,
        _ => return Err(E_INVALIDARG),
    })
}

fn is_start(end: i32) -> Answer<bool> {
    match end {
        win::TextPatternRangeEndpoint_Start => Ok(true),
        win::TextPatternRangeEndpoint_End => Ok(false),
        _ => Err(E_INVALIDARG),
    }
}

impl Span {
    fn position(&self) -> (Range<usize>, Source) {
        self.at
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn put(&self, p: &Passage, at: Range<usize>) {
        *self.at.lock().unwrap_or_else(PoisonError::into_inner) = (at, p.source());
    }

    fn request(&self, op: RangeOp) -> Answer<()> {
        let (at, source) = self.position();
        self.of.text(|_, n, p| {
            let terminal = n.text.is_some();
            let request = if let Source::Screen(old) = &source {
                let live = n.text.as_ref().ok_or(GONE)?;
                let (top, alt) = old.content.origin.ok_or(INVALID_OPERATION)?;
                let (first, other) = live.content.origin.ok_or(INVALID_OPERATION)?;
                if alt != other {
                    return Err(INVALID_OPERATION);
                }
                if let Some(now) = source.screen_range(&live.content, at.clone()) {
                    p.request(now, op)
                } else {
                    let row = |offset| {
                        old.content
                            .cell(offset)
                            .map(|(r, _, _)| top + r as u64)
                            .ok_or(INVALID_OPERATION)
                    };
                    let start = row(at.start)?;
                    let last = row(at.start.max(at.end.saturating_sub(1)))?;
                    let earliest = first.saturating_sub(live.reach.map_or(0, |r| r.first));
                    if start < earliest || (start >= first && last < first + live.grid.rows as u64)
                    {
                        return Err(INVALID_OPERATION);
                    }
                    // A retained COM range can be outside the published viewport.
                    // The window checks the absolute rows in history under the tab lock.
                    let mut prior = n.clone();
                    prior.text = Some(old.clone());
                    Passage::of(&prior).and_then(|p| p.request(at, op))
                }
            } else {
                let now = source
                    .field_range(n.value.as_deref().unwrap_or_default(), at)
                    .ok_or(INVALID_OPERATION)?;
                p.request(now, op)
            }
            .ok_or(INVALID_OPERATION)?;
            let clear =
                terminal && request.at.is_empty() && matches!(op, RangeOp::Select | RangeOp::Add);
            self.of.ask(Action::TextRange(request))?;
            if clear {
                Err(windows_sys::Win32::Foundation::S_FALSE)
            } else {
                Ok(())
            }
        })
    }

    /// With the text of now, and the part of the range that is in it.
    fn text_now<R>(&self, answer: impl FnOnce(&Passage, Range<usize>) -> Answer<R>) -> Answer<R> {
        self.of.text(|_, n, p| {
            let (at, source) = self.position();
            let now = match &n.text {
                Some(s) => source.screen_range(&s.content, at.clone()),
                None => source.field_range(n.value.as_deref().unwrap_or_default(), at.clone()),
            };
            answer(p, now.unwrap_or_else(|| p.clamp(&at)))
        })
    }

    fn end_of(&self, start: bool) -> Answer<usize> {
        self.text_now(|_, r| Ok(if start { r.start } else { r.end }))
    }

    /// Puts one end somewhere. The other one goes along rather than being passed.
    fn put_end(&self, p: &Passage, start: bool, to: usize, range: &Range<usize>) {
        self.put(
            p,
            if start {
                to..range.end.max(to)
            } else {
                range.start.min(to)..to
            },
        );
    }

    fn same(&self, other: &Self) -> bool {
        self.of.same(&other.of) && self.position().0 == other.position().0
    }

    fn compare_ends(&self, end: i32, other: &Self, of: i32) -> Answer<i32> {
        if !self.of.same(&other.of) {
            return Err(E_INVALIDARG);
        }
        let (a, b) = (self.end_of(is_start(end)?)?, other.end_of(is_start(of)?)?);
        Ok((a as i64 - b as i64) as i32)
    }

    fn expand(&self, to: i32) -> Answer<()> {
        let to = unit(to)?;
        self.text_now(|p, range| {
            self.put(p, p.expand(&range, to));
            Ok(())
        })
    }

    fn find(&self, words: &str, backward: bool, any_case: bool) -> Answer<Option<Self>> {
        if words.is_empty() {
            return Err(E_INVALIDARG);
        }
        self.text_now(|p, range| {
            let found = p.find(&range, words, backward, any_case);
            Ok(found.map(|r| self.of.span(p, r)))
        })
    }

    fn attribute(&self, attribute: i32) -> Answer<Option<Value>> {
        self.of.text(|_, n, _| {
            Ok(Some(match attribute {
                id::READ_ONLY => Value::Bool(!n.allows.has(Allows::SET_VALUE)),
                _ => Value::NotSupported,
            }))
        })
    }

    fn bounds(&self) -> Answer<Vec<f64>> {
        let mut out = Vec::new();
        for area in self.text_now(|p, range| Ok(p.areas(&range)))? {
            let ((left, top), (right, bottom)) = self.of.on_screen(area)?;
            out.extend([left, top, right - left, bottom - top]);
        }
        Ok(out)
    }

    fn element(&self) -> Answer<Element> {
        self.of.node(|_, _| Ok(self.of.clone()))
    }

    fn text(&self, most: i32) -> Answer<String> {
        let most = match most {
            -1 => usize::MAX,
            n => usize::try_from(n).map_err(|_| E_INVALIDARG)?,
        };
        self.text_now(|p, range| Ok(p.slice_utf16(&range, most).into()))
    }

    fn shift(&self, by: i32, count: i32) -> Answer<i32> {
        let by = unit(by)?;
        self.text_now(|p, range| {
            let (range, moved) = p.shift(&range, by, count);
            self.put(p, range);
            Ok(moved)
        })
    }

    fn shift_end(&self, end: i32, by: i32, count: i32) -> Answer<i32> {
        let (start, by) = (is_start(end)?, unit(by)?);
        self.text_now(|p, range| {
            let from = if start { range.start } else { range.end };
            let (to, moved) = p.step(from, by, count);
            self.put_end(p, start, to, &range);
            Ok(moved)
        })
    }

    fn set_end(&self, end: i32, other: &Self, of: i32) -> Answer<()> {
        if !self.of.same(&other.of) {
            return Err(E_INVALIDARG);
        }
        let (start, to) = (is_start(end)?, other.end_of(is_start(of)?)?);
        self.text_now(|p, range| {
            self.put_end(p, start, to, &range);
            Ok(())
        })
    }

    /// The fields that stand in this part of the text.
    fn children(&self) -> Answer<Vec<Element>> {
        self.of.text(|tree, n, p| {
            let range = p.clamp(&self.position().0);
            let touches = |id: &&Id| {
                let area = tree.get(**id).and_then(|c| c.area);
                area.is_some_and(|area| {
                    let child = p.within(area);
                    child.start < range.end && range.start < child.end
                })
            };
            let inside = n.children.iter().filter(touches);
            Ok(inside.map(|id| self.of.of(tree, *id)).collect())
        })
    }
}
