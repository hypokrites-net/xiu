//! The page of a new tab: a line to type into, a tile for each kind of session, and a card for each place that is there
//! or was found. This file has what a press or a key on it does. Every choice ends as words for the line, which the
//! window opens as it opens what somebody typed there.
use super::*;
use crate::window::newtab::FOLDER;
use draw::page;
pub(in crate::window) use draw::{Colours, colours};
use kinds::zero::Secret;
use kinds::{KINDS, Kind};
use lhtml_engine::display_list::Rect;
use places::{MOST, Model};
use std::sync::mpsc::{Receiver, Sender, channel};
use xiu_core::found::{Found, Places, Sources};
use xiu_core::menu::OnPlace;

mod draw;
mod kinds;
mod places;

/// So many suggestions stand under the line.
const ROWS: usize = 6;
/// The `id` of the line, and that of the field for a password.
const LINE_ID: &str = "line";
const SECRET_ID: &str = "secret";

/// What was chosen, until the window opens it.
pub(super) struct Chosen {
    words: String,
    /// In another tab, and this page stays.
    aside: bool,
    password: Option<(kinds::Hand, Secret)>,
}

/// Looks for places beside the window, and has what was found up to now.
#[derive(Default)]
pub(super) struct Finder {
    pub sources: Option<Sources>,
    pub found: Places,
    channel: Option<(Sender<Found>, Receiver<Found>)>,
}

/// What stands in the fields of a pop-up. The password is not among it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Fields {
    parts: Vec<String>,
    whole: String,
}

impl Fields {
    fn new(kind: &Kind) -> Self {
        Self {
            parts: vec![String::new(); kind.parts.len()],
            whole: String::new(),
        }
    }
}

/// The pop-up of a kind.
struct Pop {
    /// Its place in the table.
    kind: usize,
    fields: Fields,
    secret: Secret,
    /// The place at which `Tab` stops, by the number of its card.
    place: usize,
    all: bool,
    /// Where the page was scrolled to when it opened.
    top: f32,
    aside: bool,
    /// What had the focus before.
    from: String,
}

pub(super) struct Picker {
    model: Model,
    kinds: &'static [Kind],
    /// What stands in the line, and what stood there when the suggestions were made for it.
    text: String,
    line: String,
    rows: Vec<String>,
    chosen: Option<usize>,
    /// The tile and the card at which `Tab` stops.
    tile: String,
    card: usize,
    all: bool,
    pop: Option<Pop>,
    /// What was typed in the pop-ups that were closed.
    kept: HashMap<&'static str, Fields>,
    /// What was found and would have moved the thing under the pointer, which was here.
    held: Option<((f64, f64), Model)>,
}

impl Picker {
    fn new(model: Model) -> Self {
        let card = model.shown().next().unwrap_or(0);
        Self {
            model,
            kinds: &KINDS,
            text: String::new(),
            line: String::new(),
            rows: Vec::new(),
            chosen: None,
            tile: String::new(),
            card,
            all: false,
            pop: None,
            kept: HashMap::new(),
            held: None,
        }
    }

    /// The kinds that can work here.
    fn kinds(&self) -> impl Iterator<Item = &'static Kind> + use<> {
        let systems = self.model.systems;
        self.kinds.iter().filter(move |kind| (kind.works)(systems))
    }

    fn kind(&self, id: &str) -> Option<&'static Kind> {
        kinds::place(self.kinds, id).map(|at| &self.kinds[at])
    }

    /// Whether there is a field for a password, and it has the focus.
    fn has_secret(&self, focus: Option<&str>) -> bool {
        let kind = self.pop.as_ref().map(|pop| &self.kinds[pop.kind]);
        kind.is_some_and(|kind| kind.password.is_some()) && focus == Some(SECRET_ID)
    }

    /// `Tab` stops at what had the focus last in its group.
    fn stop_at(&mut self, id: &str) {
        if let Some(tile) = id.strip_prefix("tile-") {
            self.tile = tile.into();
        } else if let Some(Ok(card)) = id.strip_prefix("card").map(str::parse) {
            self.card = card;
        } else if let (Some(Ok(place)), Some(pop)) =
            (id.strip_prefix("place").map(str::parse), &mut self.pop)
        {
            pop.place = place;
        }
    }

    /// After the cards of `old` became others. Gives what [`Picker::go_back`] takes.
    fn go_with_cards(&mut self, old: &Model) -> (usize, Option<(usize, String)>) {
        let was = (
            self.card,
            self.pop.as_ref().map(|pop| (pop.place, pop.from.clone())),
        );
        let first = self.model.shown().next().unwrap_or(0);
        self.card = self.model.number_of(old, self.card).unwrap_or(first);
        if let Some(pop) = &mut self.pop {
            pop.place = self.model.number_of(old, pop.place).unwrap_or(0);
            pop.from = carried(&pop.from, old, &self.model).unwrap_or_default();
        }
        was
    }

    fn go_back(&mut self, (card, pop): (usize, Option<(usize, String)>)) {
        self.card = card;
        if let (Some(pop), Some((place, from))) = (&mut self.pop, pop) {
            (pop.place, pop.from) = (place, from);
        }
    }

    /// Brings the address of a card into the parts of the open pop-up.
    fn fill(&mut self, card: usize) {
        let Some(pop) = &mut self.pop else {
            return;
        };
        let kind = &self.kinds[pop.kind];
        let card = self.model.cards.get(card);
        let Some(whole) = card.and_then(|card| card.whole_for(kind.id)) else {
            return;
        };
        if let Some(parts) = (kind.read)(&whole) {
            pop.fields = Fields { parts, whole };
        }
    }

    /// Takes over what was typed. The parts and the whole address follow each other: gives the fields that are to
    /// have another text.
    fn take_typed(&mut self, field: impl Fn(&str) -> String) -> Vec<(String, String)> {
        let Some(pop) = &mut self.pop else {
            self.text = field(LINE_ID);
            return Vec::new();
        };
        let kind = &self.kinds[pop.kind];
        if kind.whole.is_none() {
            return Vec::new();
        }
        let id = |at: usize| format!("part{at}");
        let parts: Vec<String> = (0..kind.parts.len()).map(|at| field(&id(at))).collect();
        let whole = field("whole");
        if parts != pop.fields.parts {
            pop.fields.whole = (kind.write)(&parts);
            pop.fields.parts = parts;
            return vec![("whole".into(), pop.fields.whole.clone())];
        }
        if whole == pop.fields.whole {
            return Vec::new();
        }
        let read = (kind.read)(&whole);
        pop.fields.whole = whole;
        let Some(read) = read.filter(|read| *read != pop.fields.parts) else {
            return Vec::new();
        };
        pop.fields.parts.clone_from(&read);
        read.into_iter()
            .enumerate()
            .map(|(at, part)| (id(at), part))
            .collect()
    }
}

/// The `id` that this thing has when the cards are those of `new`. None where its place has gone.
fn carried(id: &str, old: &Model, new: &Model) -> Option<String> {
    if id.is_empty() || id.starts_with("row") {
        return None;
    }
    for start in ["card", "more", "place", "edit"] {
        if let Some(Ok(at)) = id.strip_prefix(start).map(str::parse) {
            let to = new.number_of(old, at)?;
            // In a pop-up the places that were taken off the page stand, too.
            let gone = new.cards[to].off && matches!(start, "card" | "more");
            return (!gone).then(|| format!("{start}{to}"));
        }
    }
    let there = match id {
        "clear" => new.recents,
        "back" => new.cards.iter().any(|card| card.off),
        _ => true,
    };
    there.then(|| id.into())
}

/// Where the shell starts for the card of this path: in the folder, or in the folder of what is a file.
fn shell_folder(path: String) -> String {
    let whole = std::path::Path::new(&path);
    let above = whole.parent().filter(|_| whole.is_file());
    above.map_or(path.clone(), |above| above.to_string_lossy().into_owned())
}

/// Where an arrow leads from the thing `at` among things in rows. None where it leads nowhere.
fn beside(places: &[Rect], at: usize, key: &str) -> Option<usize> {
    let here = places.get(at)?;
    let middle = |r: &Rect| r.x + r.width / 2.;
    // The nearest row on that side, and in it the nearest thing.
    let row = |below: bool| {
        let far = |r: &Rect| if below { r.y - here.y } else { here.y - r.y };
        let near = |r: &Rect| (far(r), (middle(r) - middle(here)).abs());
        let there = places.iter().enumerate().filter(|(_, r)| far(r) > 1.);
        there
            .min_by(|(_, a), (_, b)| {
                let ((a, a_side), (b, b_side)) = (near(a), near(b));
                a.total_cmp(&b).then(a_side.total_cmp(&b_side))
            })
            .map(|(at, _)| at)
    };
    match key {
        "ArrowLeft" => at.checked_sub(1),
        "ArrowRight" => Some(at + 1).filter(|at| *at < places.len()),
        "ArrowUp" => row(false),
        "ArrowDown" => row(true),
        "Home" => Some(0),
        "End" => places.len().checked_sub(1),
        _ => None,
    }
}

/// The group of things among which the arrows go.
fn group(id: &str) -> Option<&'static str> {
    let number = |start: &str| {
        let rest = id.strip_prefix(start);
        rest.is_some_and(|rest| rest.parse::<usize>().is_ok())
    };
    match id {
        _ if id.starts_with("tile-") => Some("tile-"),
        _ if number("card") => Some("card"),
        _ if number("place") => Some("place"),
        _ => None,
    }
}

impl<P: Clone + Send + Sync + 'static> Xiu<P> {
    fn picker_model(&self) -> Option<Model> {
        let window = self.window.as_ref();
        let light = window.and_then(|w| w.theme()) == Some(winit::window::Theme::Light);
        let contrast = self.visuals.visual_preferences().high_contrast;
        let found = &self.html.finder.found;
        Some(Model::of(self.shell.as_ref()?, found, light, contrast))
    }

    /// Looks for places on threads of their own. The page is there meanwhile.
    fn find_places(&mut self) {
        let finder = &mut self.html.finder;
        let Some(sources) = &finder.sources else {
            return;
        };
        let (tell, _) = finder.channel.get_or_insert_with(channel);
        let (tell, events) = (tell.clone(), self.events.clone());
        sources.look(move |found| {
            if tell.send(found).is_ok() {
                events.send(xiu_core::wake::UserEvent::Wake);
            }
        });
    }

    /// The page of the new tab in front is there and says what is so now, and its suggestions go by its line.
    pub(super) fn sync_picker(&mut self) {
        let Some(id) = self.surfaces.picker() else {
            return;
        };
        if self.closing.is_some() || self.html.broken == Some(id) {
            return;
        }
        let finder = &mut self.html.finder;
        if let Some((_, there)) = &finder.channel {
            there.try_iter().for_each(|found| finder.found.take(found));
        }
        let Some(model) = self.picker_model() else {
            return;
        };
        if self.html.picker.is_none() {
            if cfg!(windows)
                && let Some(shell) = self.shell.as_mut().filter(|s| s.offers().is_none())
            {
                shell.want_offers();
            }
            self.write_picker(id, model);
            self.find_places();
            return;
        }
        // What an input method has not committed stands in its field, and is not to be written there for good.
        if self.composing {
            return;
        }
        self.read_picker();
        self.show_model(model);
        self.suggest();
    }

    /// Shows what is so now. What was only found waits while it would take away what the pointer is on.
    fn show_model(&mut self, mut model: Model) {
        let Some(picker) = &self.html.picker else {
            return;
        };
        model.stay_as(&picker.model);
        if picker.model == model {
            return;
        }
        let found = picker.model.mine == model.mine;
        let point = self.widget_pointer.point;
        if found {
            let pressed = self.html.mouse.is_some() || self.html.touch.is_some();
            let waits = picker.held.as_ref();
            if pressed || waits.is_some_and(|(at, held)| Some(*at) == point && *held == model) {
                return;
            }
        }
        let under = self.under_pointer().filter(|_| found);
        let focus = self.picker_focus();
        let caret = self.picker_caret();
        let Some(picker) = &mut self.html.picker else {
            return;
        };
        // The numbers of the cards are others now, and whatever names one goes with its place.
        let old = std::mem::replace(&mut picker.model, model);
        let was = picker.go_with_cards(&old);
        let to = carried(&focus, &old, &picker.model).unwrap_or_else(|| LINE_ID.into());
        let still = under.as_ref().map(|id| carried(id, &old, &picker.model));
        picker.held = None;
        self.rewrite_picker(&to);
        if let Some(still) = still
            && (still.is_none() || self.under_pointer() != still)
            && let Some(picker) = &mut self.html.picker
        {
            let new = std::mem::replace(&mut picker.model, old);
            picker.held = point.map(|at| (at, new));
            picker.go_back(was);
            self.rewrite_picker(&focus);
        }
        self.put_caret(caret);
    }

    /// Where the caret of the focused field is seen.
    fn picker_caret(&self) -> Option<f32> {
        let page = self.html.source.as_ref()?.lock().ok()?;
        page.caret().filter(|_| page.typing()).map(|caret| caret.x)
    }

    /// In a field that was written anew the caret is at the end. It goes back to where it was.
    fn put_caret(&mut self, to: Option<f32>) {
        let page = self.html.source.as_ref().and_then(|s| s.lock().ok());
        let (Some(to), Some(mut page)) = (to, page) else {
            return;
        };
        let mut at = page.caret().map_or(to, |caret| caret.x);
        while page.typing() && at > to + 0.5 {
            page.send(Command::Engine(Input::Key(Key::Left)));
            let next = page.caret().map_or(to, |caret| caret.x);
            if next >= at {
                break;
            }
            at = next;
        }
    }

    /// The `id` of what is under the pointer on the page.
    fn under_pointer(&self) -> Option<String> {
        let node = self.html_at(self.widget_pointer.point?)?.node?;
        self.html.source.as_ref()?.lock().ok()?.id_of(node)
    }

    fn write_picker(&mut self, id: u64, model: Model) {
        let picker = Picker::new(model);
        let html = page(&picker, LINE_ID);
        self.html.generation += 1;
        let generation = self.html.generation;
        let source = match self.html.spare.take() {
            Some(spare) => {
                if let Ok(mut page) = spare.lock() {
                    page.renew(&html, generation);
                    page.set_scroll([0.; 2]);
                }
                Ok(spare)
            }
            None => {
                let viewport = self.page_viewport();
                self.html.writer.write(&html, viewport, generation)
            }
        };
        match source {
            Ok(source) => {
                self.html.source = Some(source);
                self.html.picker = Some(picker);
                self.surfaces.page_name = Some("New tab".into());
                self.show_source();
                self.update_title();
            }
            Err(why) => {
                log::warn!("cannot write the page of a new tab: {why}");
                self.html.broken = Some(id);
                self.surfaces.page_notice = Some(super::lifecycle::NO_PICKER.into());
            }
        }
        self.html_redraw();
    }

    /// Writes a page of Xiu's own for the tab in front, over the one that it has. False when that failed.
    pub(in crate::window) fn write_own(&mut self, id: u64, html: &str) -> bool {
        self.html.generation += 1;
        let generation = self.html.generation;
        if let Some(source) = &self.html.source {
            if let Ok(mut page) = source.lock() {
                page.renew(html, generation);
            }
            return true;
        }
        let source = match self.html.spare.take() {
            Some(spare) => {
                if let Ok(mut page) = spare.lock() {
                    page.renew(html, generation);
                }
                Ok(spare)
            }
            None => {
                let viewport = self.page_viewport();
                self.html.writer.write(html, viewport, generation)
            }
        };
        match source {
            Ok(source) => {
                self.html.source = Some(source);
                self.show_source();
                true
            }
            Err(why) => {
                log::warn!("cannot write a page of Xiu's own: {why}");
                self.html.broken = Some(id);
                self.surfaces.page_notice = Some(super::lifecycle::NO_PICKER.into());
                false
            }
        }
    }

    /// The tab whose page stopped.
    pub(in crate::window) fn broken_tab(&self) -> Option<u64> {
        self.html.broken
    }

    /// The `id` of what has the focus on the page.
    fn picker_focus(&self) -> String {
        let page = self.html.source.as_ref().and_then(|s| s.lock().ok());
        page.and_then(|page| page.focused_id()).unwrap_or_default()
    }

    /// Takes over what was typed on the page.
    fn read_picker(&mut self) {
        let source = self.html.source.as_ref().and_then(|s| s.lock().ok());
        let (Some(mut page), Some(picker)) = (source, &mut self.html.picker) else {
            return;
        };
        let others = picker.take_typed(|id| page.field(id));
        if !others.is_empty() {
            page.set_fields(&others);
            drop(page);
            self.html_redraw();
        }
    }

    /// Writes the page anew, with the focus at `focus`. What was typed has to be read before.
    fn rewrite_picker(&mut self, focus: &str) {
        let Some(picker) = &mut self.html.picker else {
            return;
        };
        picker.stop_at(focus);
        let html = page(picker, focus);
        self.html.generation += 1;
        if let Some(mut page) = self.html.source.as_ref().and_then(|s| s.lock().ok()) {
            page.renew(&html, self.html.generation);
        }
        if let Some(at) = self.widget_pointer.point.and_then(|at| self.html_at(at)) {
            self.html_send(Command::Hover(Some(at.start)));
        }
        self.html_redraw();
    }

    /// The focus goes to `id`, which comes into view.
    fn focus_picker(&mut self, id: &str) {
        self.rewrite_picker(id);
        if let Some(mut page) = self.html.source.as_ref().and_then(|s| s.lock().ok()) {
            page.reveal_focus();
        }
    }

    /// After the line changed by hand, by a paste or by an input method.
    fn suggest(&mut self) {
        let Some(picker) = &mut self.html.picker else {
            return;
        };
        if picker.pop.is_some() || picker.text == picker.line {
            return;
        }
        let Some(mut page) = self.html.source.as_ref().and_then(|s| s.lock().ok()) else {
            return;
        };
        picker.rows = if picker.text.is_empty() {
            Vec::new()
        } else {
            picker.model.suggestions(&picker.text, ROWS)
        };
        picker.chosen = None;
        page.set_rows(&picker.rows);
        drop(page);
        picker.line.clone_from(&picker.text);
        self.html_redraw();
    }

    /// The next suggestion, or the one before, stands in the line. On an empty line they are the profiles.
    fn step_picker(&mut self, back: bool) {
        self.read_picker();
        self.suggest();
        let Some(picker) = &mut self.html.picker else {
            return;
        };
        if picker.rows.is_empty() {
            let names = picker.model.profiles().map(str::to_owned);
            picker.rows = names.take(ROWS).collect();
        }
        let Some(last) = picker.rows.len().checked_sub(1) else {
            return;
        };
        let next = match picker.chosen {
            Some(0) if back => last,
            Some(at) if back => at - 1,
            Some(at) => (at + 1) % (last + 1),
            None if back => last,
            None => 0,
        };
        picker.chosen = Some(next);
        picker.line.clone_from(&picker.rows[next]);
        picker.text.clone_from(&picker.line);
        self.focus_picker(LINE_ID);
    }

    /// The arrows go through the tiles, the cards or the places of a pop-up. A place that is reached fills the parts.
    fn move_in_group(&mut self, group: &str, from: &str, key: &str) {
        let page = self.html.source.as_ref().and_then(|s| s.lock().ok());
        let mut ids = page.map(|page| page.ids()).unwrap_or_default();
        ids.retain(|(id, _)| self::group(id) == Some(group));
        let Some(at) = ids.iter().position(|(id, _)| id == from) else {
            return;
        };
        let places: Vec<Rect> = ids.iter().map(|(_, place)| *place).collect();
        let Some(to) = beside(&places, at, key) else {
            return;
        };
        let to = ids.swap_remove(to).0;
        self.read_picker();
        if let (Some(picker), Some(Ok(card))) = (
            &mut self.html.picker,
            to.strip_prefix("place").map(str::parse),
        ) {
            picker.fill(card);
        }
        self.focus_picker(&to);
    }

    /// The keys that the page of a new tab has beside those of every page.
    pub(super) fn picker_key(&mut self, stroke: &Stroke) -> bool {
        let page = self.html.source.as_ref().and_then(|s| s.lock().ok());
        let (Some(page), Some(picker)) = (page, &self.html.picker) else {
            return false;
        };
        let focus = page.focused_id().unwrap_or_default();
        let typing = page.typing();
        let on_line = focus == LINE_ID;
        let empty = on_line && page.field(LINE_ID).is_empty();
        drop(page);
        let over = picker.pop.is_some();
        let plain = (stroke.mods - ModifiersState::SHIFT).is_empty();
        let digit = stroke.text.as_deref().and_then(|t| t.parse::<usize>().ok());
        let digit = digit.filter(|n| plain && empty && (1..=9).contains(n));
        let name = stroke.logical.as_str();
        let held = matches!(name, "Enter" | "Escape") || (!typing && matches!(name, " " | "Space"));
        if stroke.repeat && (held || digit.is_some()) {
            return true;
        }
        let cards = &picker.model.cards;
        if let Some(at) = digit.and_then(|n| cards.iter().position(|c| c.digit == Some(n))) {
            self.html_key_is_down(stroke);
            self.press_picker(&format!("card:{at}"));
            return true;
        }
        let shift = stroke.mods == ModifiersState::SHIFT;
        if name == "ContextMenu" || (name == "F10" && shift) {
            if let Some(Ok(card)) = focus.strip_prefix("card").map(str::parse) {
                self.html_key_is_down(stroke);
                self.open_place_menu(card, None);
                return true;
            }
            return false;
        }
        // What is typed goes to the line, from wherever one is on the page. The page then takes it as any field does.
        let word = stroke
            .text
            .as_deref()
            .is_some_and(|text| !text.trim().is_empty() && !text.chars().any(char::is_control));
        if word && !typing && !over && (plain || stroke.altgr) {
            self.read_picker();
            self.focus_picker(LINE_ID);
            return false;
        }
        if !stroke.mods.is_empty() {
            return false;
        }
        match name {
            "Escape" => {
                self.html_key_is_down(stroke);
                if over {
                    self.close_pop();
                } else {
                    self.leave_picker();
                }
                self.html_redraw();
            }
            "ArrowUp" | "ArrowDown" if on_line => self.step_picker(name == "ArrowUp"),
            // The button beside a place, and back.
            "ArrowRight" if focus.starts_with("place") => {
                let beside = focus.replacen("place", "edit", 1);
                let page = self.html.source.as_ref().and_then(|s| s.lock().ok());
                if page.is_some_and(|page| page.ids().iter().any(|(id, _)| *id == beside)) {
                    self.read_picker();
                    self.focus_picker(&beside);
                }
            }
            "ArrowLeft" if focus.starts_with("edit") => {
                self.read_picker();
                self.focus_picker(&focus.replacen("edit", "place", 1));
            }
            "ArrowUp" | "ArrowDown" | "ArrowLeft" | "ArrowRight" | "Home" | "End" => {
                let Some(group) = group(&focus) else {
                    return false;
                };
                self.move_in_group(group, &focus, name);
            }
            _ => return false,
        }
        true
    }

    /// What is typed into the field for a password goes no further than this. The page has a dot for each letter.
    pub(super) fn keep_secret(&mut self, command: &Command) -> bool {
        let Some(picker) = self.html.picker.as_mut().filter(|p| p.pop.is_some()) else {
            return false;
        };
        let page = self.html.source.as_ref().and_then(|s| s.lock().ok());
        let focus = page.and_then(|page| page.focused_id());
        if !picker.has_secret(focus.as_deref()) {
            return false;
        }
        let Some(pop) = &mut picker.pop else {
            return false;
        };
        match command {
            Command::Engine(Input::Text(text)) | Command::Commit(text) => {
                let mut buffer = [0; 4];
                for c in text.chars().filter(|c| !c.is_control()) {
                    pop.secret.push(c.encode_utf8(&mut buffer));
                }
            }
            Command::Engine(Input::Key(Key::Backspace)) => {
                pop.secret.pop();
            }
            Command::Engine(Input::Key(
                Key::Delete | Key::Left | Key::Right | Key::Home | Key::End | Key::Up | Key::Down,
            )) => return true,
            _ => return false,
        }
        self.read_picker();
        self.focus_picker(SECRET_ID);
        true
    }

    fn open_pop(&mut self, kind: usize, card: Option<usize>, aside: bool) {
        self.read_picker();
        let from = self.picker_focus();
        let page = self.html.source.as_ref().and_then(|s| s.lock().ok());
        let top = page.and_then(|page| page.origin()).unwrap_or_default()[1];
        let Some(picker) = &mut self.html.picker else {
            return;
        };
        let row = &picker.kinds[kind];
        let places = picker.model.of_kind(row);
        let fields = picker.kept.get(row.id).cloned();
        picker.pop = Some(Pop {
            kind,
            fields: fields.unwrap_or_else(|| Fields::new(row)),
            secret: Secret::default(),
            place: card.or(places.first().copied()).unwrap_or(0),
            all: false,
            top,
            aside,
            from,
        });
        // A pop-up for one place is about its parts.
        let focus = match (card, places.first()) {
            (Some(card), _) => {
                picker.fill(card);
                "part0".into()
            }
            (None, Some(first)) => format!("place{first}"),
            (None, None) if row.parts.is_empty() => "whole".into(),
            (None, None) => "part0".into(),
        };
        self.focus_picker(&focus);
    }

    /// The pop-up goes, and a password with it. What else was typed is there when it opens again.
    fn close_pop(&mut self) {
        self.read_picker();
        let Some(picker) = &mut self.html.picker else {
            return;
        };
        let Some(pop) = picker.pop.take() else {
            return;
        };
        picker.kept.insert(picker.kinds[pop.kind].id, pop.fields);
        let focus = match pop.from.as_str() {
            "" => LINE_ID.into(),
            _ => pop.from,
        };
        self.focus_picker(&focus);
    }

    /// The place of this card opens, or its pop-up where something is missing.
    fn press_card(&mut self, card: usize, aside: bool) {
        let Some(picker) = &self.html.picker else {
            return;
        };
        let Some(is) = picker.model.cards.get(card) else {
            return;
        };
        if !is.incomplete {
            let words = is.words.clone();
            self.choose_words(words, aside, None);
        } else if let Some(kind) = kinds::place(picker.kinds, is.kind) {
            if picker.pop.is_none() {
                self.open_pop(kind, Some(card), aside);
            } else {
                self.fill_from(card);
            }
            self.surfaces.message = Some("Type the user, too".into());
        }
    }

    /// A place in a pop-up. That of another kind opens as the pop-up's kind does: the folders of a computer of SSH.
    fn press_place(&mut self, card: usize, aside: bool) {
        let lent = self.html.picker.as_ref().and_then(|picker| {
            let kind = picker.kinds[picker.pop.as_ref()?.kind].id;
            let is = picker.model.cards.get(card)?;
            let whole = is.whole_for(kind).filter(|_| is.kind != kind)?;
            Some((whole, is.incomplete))
        });
        match lent {
            None => self.press_card(card, aside),
            Some((_, true)) => {
                self.fill_from(card);
                self.surfaces.message = Some("Type the user, too".into());
            }
            Some((whole, false)) => self.choose_words(whole, aside, None),
        }
    }

    /// The parts of the open pop-up are those of this place, to be changed.
    fn fill_from(&mut self, card: usize) {
        self.read_picker();
        if let Some(picker) = &mut self.html.picker {
            picker.fill(card);
        }
        self.focus_picker("part0");
    }

    fn choose_words(
        &mut self,
        words: String,
        aside: bool,
        password: Option<(kinds::Hand, Secret)>,
    ) {
        if aside {
            self.close_pop();
        }
        self.html.chosen = Some(Chosen {
            words,
            aside,
            password,
        });
    }

    /// What a button or `Enter` in a field asks for.
    pub(super) fn press_picker(&mut self, press: &str) {
        self.read_picker();
        let Some(picker) = &mut self.html.picker else {
            return;
        };
        let (what, of) = press.split_once(':').unwrap_or((press, ""));
        let at = of.parse().unwrap_or(usize::MAX);
        let aside = picker.pop.as_ref().is_some_and(|pop| pop.aside);
        match what {
            "line" | "row" => {
                let text = match what {
                    "row" => picker.rows.get(at).cloned().unwrap_or_default(),
                    _ => picker.text.trim().to_owned(),
                };
                if text.is_empty() {
                    let default = picker.model.default.clone();
                    self.choose_words(default, false, None);
                } else if let Some(card) = picker.model.named(&text) {
                    self.press_card(card, false);
                } else {
                    self.choose_words(text, false, None);
                }
            }
            "card" => self.press_card(at, false),
            "place" => self.press_place(at, aside),
            "edit" => self.fill_from(at),
            "more" => self.open_place_menu(at, self.widget_pointer.point),
            "tile" => {
                if let Some(kind) = kinds::place(picker.kinds, of) {
                    self.open_pop(kind, None, false);
                }
            }
            "close" => self.close_pop(),
            "go" => {
                let Some(pop) = &mut picker.pop else { return };
                let kind = &picker.kinds[pop.kind];
                match (kind.words)(&pop.fields.whole) {
                    Ok(words) => {
                        let hand = kind
                            .password
                            .map(|hand| (hand, std::mem::take(&mut pop.secret)));
                        let handed = hand.is_some();
                        self.choose_words(words, aside, hand);
                        // Its dots go with it: when the address is refused, it has to be typed again.
                        if handed {
                            self.rewrite_picker("go");
                        }
                    }
                    Err(missing) => self.surfaces.message = Some(missing.into()),
                }
            }
            "all" => {
                picker.all = !picker.all;
                if !picker.all && picker.model.shown().position(|c| c == picker.card) >= Some(MOST)
                {
                    picker.card = picker.model.shown().next().unwrap_or(0);
                }
                self.rewrite_picker("all");
            }
            "allplaces" => {
                let Some(pop) = &mut picker.pop else { return };
                pop.all = true;
                let id = format!("place{}", pop.place);
                self.rewrite_picker(&id);
            }
            "back" | "clear" => {
                // What another window opened or took off since counts, too.
                self.read_recents();
                if let Some(shell) = &mut self.shell {
                    if what == "back" {
                        shell.take_off_page(None);
                    } else {
                        shell.clear_recents();
                    }
                }
                self.keep_row();
            }
            "always" => {
                if let Some(shell) = &mut self.shell {
                    shell.choose_new_tabs(shell.new_tabs().other());
                }
                self.keep_row();
            }
            _ => {}
        }
        self.html_redraw();
    }

    /// Opens what was chosen on the page of a new tab. Whether there was anything.
    pub(in crate::window) fn open_chosen(&mut self, host: &tabs::Launchers<'_>) -> bool {
        let granted = self.grant_folders(host);
        let Some(chosen) = self.html.chosen.take() else {
            return granted;
        };
        if self.surfaces.picker().is_none() || (chosen.aside && self.full()) {
            return true;
        }
        if let Some((hand, secret)) = chosen.password {
            hand(&chosen.words, secret);
        }
        if !chosen.aside {
            self.open_text(&chosen.words, host);
            return true;
        }
        self.leave_for_new_tab();
        let id = self.surfaces.tabs.push_picker();
        self.choose(id);
        self.open_text(&chosen.words, host);
        // Refused, the empty tab goes again, and the reason stays. A question about a page still needs it, and
        // whoever answers no does without it.
        if self.surfaces.menu.is_some() {
            self.html.asks_aside = Some(id);
        } else if self.surfaces.picker() == Some(id) {
            let why = self.surfaces.message.take();
            self.leave_picker();
            self.surfaces.message = why;
        }
        true
    }

    /// The right button on a card or on a place of a pop-up. Whether there was one.
    pub(super) fn menu_under_pointer(&mut self) -> bool {
        if self.html.picker.is_none() {
            return false;
        }
        let id = self.under_pointer().unwrap_or_default();
        let card = ["card", "more"]
            .iter()
            .find_map(|start| id.strip_prefix(start)?.parse().ok());
        if let Some(card) = card {
            self.open_place_menu(card, self.widget_pointer.point);
        }
        card.is_some()
    }

    /// The menu of a card, at the pointer or at the card.
    fn open_place_menu(&mut self, card: usize, at: Option<(f64, f64)>) {
        let Some(picker) = &self.html.picker else {
            return;
        };
        let Some(is) = picker.model.cards.get(card) else {
            return;
        };
        let mut items = Vec::new();
        let mut add = |id, name: &str, action| {
            let action = menu::Action::Place(action);
            items.push(MenuItem::new(id, name, Scope::Window, action));
        };
        add("place.open", "Open", OnPlace::Open);
        add("place.aside", "Open in another tab", OnPlace::Aside);
        // The card of a folder opens it in the tab, and that of a computer a session on it. Each has the other, too.
        if is.folder().is_some() {
            add("place.shell", "Open a shell here", OnPlace::Shell);
        }
        if is.whole_for("sftp").is_some_and(|_| is.kind != "sftp") {
            add("place.files", "Open its files", OnPlace::Files);
        }
        let parts = picker.kind(is.kind).is_some_and(|k| !k.parts.is_empty());
        if is.profile {
            add("place.change", "Change the profile", OnPlace::Change);
        } else if parts && is.whole.is_some() {
            add("place.change", "Change before it opens", OnPlace::Change);
        }
        add("place.off", "Take it off this page", OnPlace::TakeOff);
        let title = [&is.name, &is.detail].map(|line| xiu_term::clean_title(line));
        let of = is.keys.first().cloned();
        let mut menu = Menu::new(Identity::Menu, title.to_vec(), items, 0);
        menu.at = at
            .or_else(|| self.card_point(card))
            .map(|(x, y)| (x as u32, y as u32));
        self.html.menu_of = of;
        self.cancel_html_press();
        self.cancel_composition();
        self.surfaces.menu = Some(menu);
        self.widget_pointer.layout = None;
        self.html_redraw();
    }

    /// The middle of a card in the window.
    fn card_point(&self, card: usize) -> Option<(f64, f64)> {
        let page = self.html.source.as_ref()?.lock().ok()?;
        let id = format!("card{card}");
        let (_, place) = page.ids().into_iter().find(|(other, _)| *other == id)?;
        let [left, up] = page.origin()?;
        let scale = f64::from(page.viewport().device_pixel_ratio);
        let x = f64::from(place.x + place.width / 2. - left) * scale;
        let y = f64::from(place.y + place.height / 2. - up) * scale;
        Some((x.max(0.), y.max(0.) + f64::from(self.page_room().0)))
    }

    /// An answer of the menu of a card.
    pub(super) fn place_answer(&mut self, outcome: MenuOutcome) -> bool {
        let first = self.surfaces.menu.as_ref().and_then(|m| m.items.first());
        if self.surfaces.owner() != Some(Owner::Menu)
            || first.is_none_or(|item| item.id != "place.open")
        {
            return false;
        }
        if outcome == MenuOutcome::Stay {
            return true;
        }
        self.surfaces.menu = None;
        self.widget_pointer.layout = None;
        self.html_redraw();
        let of = self.html.menu_of.take();
        let (MenuOutcome::Activate(menu::Action::Place(what)), Some(picker), Some(key)) =
            (outcome, &self.html.picker, of)
        else {
            return true;
        };
        // The cards may be others by now.
        let mut cards = picker.model.cards.iter();
        let Some(card) = cards.position(|card| card.keys.first() == Some(&key)) else {
            return true;
        };
        let is = &picker.model.cards[card];
        match what {
            OnPlace::Open => self.press_card(card, false),
            OnPlace::Aside => self.press_card(card, true),
            OnPlace::Shell => {
                if let Some(path) = is.folder() {
                    self.choose_words(format!("{FOLDER}{}", shell_folder(path)), false, None);
                }
            }
            OnPlace::Files => {
                let files = is.whole_for("sftp").filter(|_| is.kind != "sftp");
                let asks = is.incomplete;
                let pop = kinds::place(picker.kinds, "sftp");
                match (files, pop) {
                    (Some(files), _) if !asks => self.choose_words(files, false, None),
                    (Some(_), Some(kind)) => {
                        self.open_pop(kind, Some(card), false);
                        self.surfaces.message = Some("Type the user, too".into());
                    }
                    _ => {}
                }
            }
            OnPlace::Change if is.profile => {
                let name = is.name.clone();
                self.open_preferences();
                if let Some(shell) = &self.shell {
                    self.keyboard.page.choose_profile(shell, &name);
                }
            }
            OnPlace::Change => {
                if let Some(kind) = kinds::place(picker.kinds, is.kind) {
                    self.open_pop(kind, Some(card), false);
                }
            }
            OnPlace::TakeOff => {
                // Another window may have taken others off.
                self.read_recents();
                if let Some(shell) = &mut self.shell {
                    shell.take_off_page(Some(&key));
                }
                self.keep_row();
                let focus = self.picker_focus();
                if focus == format!("card{card}") {
                    self.read_picker();
                    self.rewrite_picker(LINE_ID);
                }
            }
        }
        true
    }
}

#[cfg(test)]
#[path = "picker_tests.rs"]
mod tests;
