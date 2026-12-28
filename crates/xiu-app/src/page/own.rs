//! A page that Xiu writes itself. It loads nothing. Only its buttons do something in the window: they have
//! [`PRESS`], which means nothing on a page from a file.
use super::*;
use lhtml_engine::display_list::{Color, DisplayItem, Sides};
use std::thread::JoinHandle;
use url::Url;

/// What a press on this element asks of the window.
pub(crate) const PRESS: &str = "data-press";
/// What `Enter` in this field asks.
pub(crate) const ENTER: &str = "data-enter";
/// The colour of the caret, on `body`, and that of the hints in empty fields.
pub(crate) const INK: &str = "data-ink";
pub(crate) const QUIET: &str = "data-quiet";
const ENGINE_FOCUS: Color = Color::rgba(55, 120, 210, 255);

fn load<T: TextSystem + Send>(
    engine: &mut Engine<T>,
    html: &str,
    viewport: Viewport,
) -> Result<DocumentSession, String> {
    let blank = Url::parse("about:blank").map_err(|e| e.to_string())?;
    engine
        .load(
            &DocumentInput::html(html, blank),
            viewport,
            &MemoryResolver::new(),
        )
        .map_err(|e| e.to_string())
}

impl<T: TextSystem + GlyphRasterizer + Send> LocalPage<T> {
    pub(super) fn write(
        html: &str,
        mut engine: Engine<T>,
        font_file: FontFile<T>,
        viewport: Viewport,
        generation: u64,
    ) -> Result<Self, String> {
        attempt(|| {
            let session = load(&mut engine, html, viewport)?;
            let mut page = Self::from_session(session, engine, font_file, true)?;
            page.own = true;
            page.paint_selection();
            page.navigation.generation = generation;
            Ok(page)
        })?
    }

    /// Shows `html` in place of what there was. A page from a file stays what it is.
    pub(super) fn write_again(&mut self, html: &str, generation: u64) {
        if !self.own {
            return;
        }
        let viewport = self.session.viewport();
        // Its parts that scroll by themselves and have an `id` stay where they are.
        let scrolled = self.scrolls_by_id();
        self.composed.clear();
        self.selection = None;
        self.places = places::Places::default();
        self.site = None;
        // It led to a place of the page that was there.
        self.way = None;
        self.navigation = input::Navigation::default();
        self.navigation.generation = generation;
        let mut wrong = None;
        let done = self.repaint(|engine, session| match load(engine, html, viewport) {
            Ok(new) => {
                *session = new;
                true
            }
            Err(why) => {
                wrong = Some(why);
                false
            }
        });
        if let Some(why) = done.err().or(wrong) {
            log::warn!("{why}");
            self.fonts.failed = true;
            return;
        }
        self.scroll_all(&scrolled);
        self.pan(self.origin);
    }

    /// Each part of the page that is scrolled away from its start, by its `id`.
    pub(super) fn scrolls_by_id(&self) -> Vec<(String, [f32; 2])> {
        let doc = self.session.document();
        let nodes = (0..doc.len()).filter_map(|i| doc.node_id(i));
        nodes
            .filter_map(|n| {
                let at: [f32; 2] = self.session.scroll_offset(n).into();
                (at != [0.; 2]).then_some((doc.attr(n, "id")?.to_owned(), at))
            })
            .collect()
    }

    pub(super) fn scroll_all(&mut self, to: &[(String, [f32; 2])]) {
        let doc = self.session.document();
        let found = |(id, [x, y]): &(String, [f32; 2])| {
            let node = self.by_id(id).and_then(|n| doc.node_id(n))?;
            Some((node, (*x, *y)))
        };
        let offsets: Vec<_> = to.iter().filter_map(found).collect();
        if offsets.is_empty() {
            return;
        }
        let done = self.repaint(|engine, session| {
            engine.set_element_scroll_offsets(session, &offsets);
            true
        });
        if let Err(why) = done {
            log::warn!("{why}");
        }
    }

    /// What a press at this point of the document would ask for.
    pub(super) fn press_under(&self, [x, y]: [f32; 2]) -> Option<String> {
        if !self.own {
            return None;
        }
        let doc = self.session.document();
        let node = self.session.element_at(x, y)?;
        std::iter::once(node)
            .chain(doc.ancestors(node))
            .find_map(|n| doc.attr(n, PRESS).map(str::to_owned))
    }

    /// The engine draws the caret and the hints in fields for a white ground. On this page they have the colours that
    /// its `body` names.
    pub(super) fn paint_fields(&mut self) {
        if !self.own {
            return;
        }
        let doc = self.session.document();
        let colour = |name: &str| {
            let hex = doc.body().and_then(|body| doc.attr(body, name))?;
            let rgb = u32::from_str_radix(hex.strip_prefix('#')?, 16).ok()?;
            let [_, r, g, b] = rgb.to_be_bytes();
            Some(Color::rgba(r, g, b, 255))
        };
        let (Some(ink), Some(quiet)) = (colour(INK), colour(QUIET)) else {
            return;
        };
        let list = &self.session.rendered().display_list;
        let mut list = self.painted.take().unwrap_or_else(|| list.clone());
        for item in &mut list.items {
            match item {
                DisplayItem::Rect { rect, color, .. }
                    if rect.width == 1. && *color == Color::rgba(0, 0, 0, 255) =>
                {
                    *color = ink;
                }
                DisplayItem::Text(run) if run.color == Color::rgba(117, 117, 117, 255) => {
                    run.color = quiet;
                }
                // The engine's own square line around what has the focus. These pages have a round one.
                DisplayItem::Border { colors, .. } if colors.top == ENGINE_FOCUS => {
                    *colors = Sides::all(Color::rgba(0, 0, 0, 0));
                }
                _ => {}
            }
        }
        self.painted = Some(list);
    }

    /// The number of the element with this `id`.
    pub(super) fn by_id(&self, id: &str) -> Option<usize> {
        let doc = self.session.document();
        let has = |i: &usize| {
            doc.node_id(*i)
                .is_some_and(|n| doc.attr(n, "id") == Some(id))
        };
        (0..doc.len()).find(has)
    }

    pub(super) fn field_text(&self, id: &str) -> String {
        let Some(node) = self.by_id(id).map(|n| n as u32) else {
            return String::new();
        };
        // The page of a file is asked for no password.
        let secret = self.session.document().node_id(node as usize);
        let secret = secret.filter(|_| self.own);
        if let Some(words) = secret.and_then(|n| self.session.password(n)) {
            return words.to_owned();
        }
        let mut pieces = self.read_pieces().into_iter();
        pieces
            .find_map(|piece| match piece {
                reading::Piece::Region { node: n, value, .. } if n == node => value,
                _ => None,
            })
            .unwrap_or_default()
    }

    pub(super) fn focus_id(&self) -> Option<String> {
        let focus = self.session.states().focus?;
        self.session.document().attr(focus, "id").map(str::to_owned)
    }

    /// Writes these texts into the rows `row0`, `row1` … and hides the others. What is typed stays, and the caret.
    pub(super) fn fill_rows(&mut self, rows: &[String]) {
        let mut doc = self.session.document().clone();
        let mut changed = Vec::new();
        for at in 0.. {
            let row = self.by_id(&format!("row{at}"));
            let Some(row) = row.and_then(|n| doc.node_id(n)) else {
                break;
            };
            let text = rows.get(at);
            if let Some(element) = doc.element_mut(row) {
                element.attrs.retain(|a| a.name.local != "hidden");
            }
            if text.is_none() {
                doc.set_attribute(row, "hidden", "");
            }
            doc.set_attribute(row, "class", "row");
            if let Some(words) = doc.first_child(row) {
                doc.set_text(words, text.cloned().unwrap_or_else(|| " ".into()));
                changed.push(words);
            }
            changed.push(row);
        }
        if let Some(list) = self.by_id("rows").and_then(|n| doc.node_id(n)) {
            if let Some(element) = doc.element_mut(list) {
                element.attrs.retain(|a| a.name.local != "hidden");
            }
            if rows.is_empty() {
                doc.set_attribute(list, "hidden", "");
            }
            changed.push(list);
        }
        let done = self.repaint(|engine, session| {
            engine
                .update(session, doc, &changed, &MemoryResolver::new())
                .is_ok()
        });
        if let Err(why) = done {
            log::warn!("{why}");
        }
    }

    /// Each field becomes a new one with its text: the engine keeps what was typed into the old one.
    pub(super) fn fill_fields(&mut self, fields: &[(String, String)]) {
        let mut doc = self.session.document().clone();
        let mut changed = Vec::new();
        for (id, text) in fields {
            let old = self.by_id(id).and_then(|n| doc.node_id(n));
            let Some((old, parent)) = old.and_then(|n| Some((n, doc.parent(n)?))) else {
                continue;
            };
            let Some(element) = doc.element(old) else {
                continue;
            };
            let (name, attrs) = (element.name.clone(), element.attrs.clone());
            let new = doc.create_element(name, attrs);
            doc.set_attribute(new, "value", text.as_str());
            doc.insert_before(parent, new, Some(old));
            doc.detach(old);
            // It is still in the document's table, where its name would be found first.
            if let Some(element) = doc.element_mut(old) {
                element.attrs.clear();
            }
            changed.push(parent);
        }
        if changed.is_empty() {
            return;
        }
        let done = self.repaint(|engine, session| {
            engine
                .update(session, doc, &changed, &MemoryResolver::new())
                .is_ok()
        });
        if let Err(why) = done {
            log::warn!("{why}");
        }
    }
}

type Write = fn(&str, Viewport, u64) -> Result<Shared, String>;

/// Makes the pages. The system's fonts are looked through beside the window's start, because that takes as long as the
/// rest of it.
#[derive(Default)]
pub(crate) struct Writer {
    ready: Option<JoinHandle<Engine<CosmicTextSystem>>>,
    write: Option<Write>,
}

impl Writer {
    pub(crate) fn prepare(&mut self) {
        if self.ready.is_none() && self.write.is_none() {
            let thread = std::thread::Builder::new().name("page fonts".into());
            self.ready = thread.spawn(Engine::with_system_fonts).ok();
        }
    }

    pub(crate) fn write(
        &mut self,
        html: &str,
        viewport: Viewport,
        generation: u64,
    ) -> Result<Shared, String> {
        if let Some(write) = self.write {
            return write(html, viewport, generation);
        }
        let _time = xiu_core::timed::Timed::new("write the page of a new tab");
        let engine = match self.ready.take().map(JoinHandle::join) {
            Some(Ok(engine)) => engine,
            _ => attempt(Engine::with_system_fonts)?,
        };
        let font_file = CosmicTextSystem::font_file;
        let page = LocalPage::write(html, engine, font_file, viewport, generation)?;
        Ok(Arc::new(Mutex::new(page)))
    }

    #[cfg(test)]
    pub(crate) fn fixed() -> Self {
        Self {
            ready: None,
            write: Some(|html, viewport, generation| {
                let engine = Engine::with_fixed_font();
                let page = LocalPage::write(html, engine, |_, _| None, viewport, generation)?;
                Ok(Arc::new(Mutex::new(page)))
            }),
        }
    }
}

#[cfg(test)]
pub(crate) fn first_page(html: &str, scale: f32) -> Box<dyn PageSource> {
    Box::new(
        LocalPage::write(
            html,
            Engine::with_system_fonts(),
            CosmicTextSystem::font_file,
            viewport(900. / scale, 700. / scale, scale),
            0,
        )
        .unwrap(),
    )
}
