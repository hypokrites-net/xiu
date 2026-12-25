//! A local line editor. The query, its preedit and every navigation key stay
//! in the window. Search positions use the same absolute rows as selection.
use super::{Ime, KeyContext, ModifiersState, Stroke, TabKey, Xiu};
use crate::input::preedit_caret;
use crate::tab::TabState;
use std::ops::RangeInclusive;
use xiu_core::line::LineEditor;
use xiu_core::shell::{MAX_PASTE_CHARS, cut_at_grapheme};
use xiu_term::Term;
use xiu_term::select::{Match, NoSubst};

#[derive(Clone, Copy, PartialEq, Eq)]
struct Version {
    generation: u32,
    history_epoch: u64,
    alternate: bool,
    first: u64,
    live: u64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Move {
    Refresh,
    First,
    Next,
    Previous,
}

#[derive(Default)]
pub(super) struct Find {
    pub(super) edit: LineEditor,
    pub(super) preedit: String,
    caret: usize,
    sensitive: bool,
    limited: bool,
    version: Option<Version>,
    // One count per row of history. A common single-letter query should
    // never allocate a pair of absolute points for every cell in the tab.
    counts: Vec<usize>,
    total: usize,
    index: usize,
    top: Option<u64>,
    pub(super) matches: Vec<Match>,
    current: Option<Match>,
}

fn hits(
    term: &Term,
    query: &str,
    sensitive: bool,
    rows: RangeInclusive<u64>,
    mut visit: impl FnMut(Match),
) {
    // Repeated scalars in one grapheme (e.g. a family emoji) can resolve
    // to the same pair of cells. They share one highlight and one stop.
    let mut last = None;
    term.find_rows(query, sensitive, rows, &NoSubst, |m| {
        if last != Some(m) {
            last = Some(m);
            visit(m);
        }
    });
}

impl Find {
    pub(super) fn refresh(&mut self, state: &mut TabState) {
        self.update(state, Move::Refresh);
    }

    pub(super) fn current_match(&self) -> Option<Match> {
        self.current
    }

    #[cfg(test)]
    pub(super) fn bar(&self) -> String {
        self.line().0
    }

    /// The field as drawn, and where its caret is in it. Composed text stands at the caret of
    /// the query and has a caret of its own.
    pub(super) fn line(&self) -> (String, usize) {
        let (before, after) = self.edit.display_parts();
        // Keep the insertion point in view even after a long paste.
        let skip = xiu_core::text::str_width(&before).saturating_sub(20);
        let left: String = xiu_core::text::cells(&before)
            .skip_while(|(x, _, _)| *x < skip)
            .map(|(_, g, _)| g)
            .collect();
        let right: String = xiu_core::text::cells(&after)
            .take_while(|(x, _, _)| *x < 10)
            .map(|(_, g, _)| g)
            .collect();
        let one_based = (self.index + 1).min(self.total);
        let case = if self.sensitive { "on" } else { "off" };
        let cap = if self.limited { " (limit)" } else { "" };
        let (composed, rest) = self.preedit.split_at(self.caret);
        let start = format!("Find {left}{composed}");
        let line = format!(
            "{start}|{rest}{right}{cap}  {one_based}/{}  Alt+C case {case}  Enter next  Shift+Enter prev  Esc",
            self.total
        );
        (line, start.len())
    }

    /// The query, and where the current match is, in words.
    pub(super) fn spoken(&self) -> (&LineEditor, String) {
        let mut words = if self.edit.text().is_empty() {
            String::new()
        } else if self.total == 0 {
            "no matches".into()
        } else {
            format!("{} of {}", (self.index + 1).min(self.total), self.total)
        };
        for (on, word) in [
            (self.sensitive, "match case"),
            (self.limited, "text cut at the limit"),
        ] {
            if on {
                words.push_str(if words.is_empty() { "" } else { ", " });
                words.push_str(word);
            }
        }
        (&self.edit, words)
    }

    pub(super) fn clear_preedit(&mut self) {
        self.preedit.clear();
        self.caret = 0;
    }

    fn insert(&mut self, text: &str) {
        let room = self.edit.room(MAX_PASTE_CHARS);
        let accepted = cut_at_grapheme(text, room);
        self.limited = accepted.len() < text.len();
        self.edit.insert(accepted);
    }

    fn update(&mut self, state: &mut TabState, step: Move) {
        let term = &state.term;
        let scroll = &mut state.scroll;
        let first = term.first_line();
        let live = term.line_of(0, 0);
        let version = Version {
            generation: term.generation(),
            history_epoch: state.history_epoch,
            alternate: term.alt_screen(),
            first,
            live,
        };
        let mut top = if term.alt_screen() {
            live
        } else {
            scroll.anchor.unwrap_or(live).clamp(first, live)
        };
        if step == Move::Refresh && self.version == Some(version) && self.top == Some(top) {
            return;
        }
        let query = self.edit.text();
        // Every soft wrap holds at least one scalar. Include enough neighbouring
        // rows for a match crossing either edge, even on a two-column grid.
        let overlap = query.chars().count().saturating_sub(1) as u64;
        if step == Move::First {
            self.version = None;
            self.index = 0;
        }
        if self.version != Some(version) {
            // Saved rows are immutable up to the previous live grid. Recheck
            // its boundary (a combining character may undo the last wrap).
            let start = if let Some(old) = self.version
                && !old.alternate
                && !version.alternate
                && old.history_epoch == version.history_epoch
                && old.first <= first
            {
                let gone = (first - old.first).min(self.counts.len() as u64) as usize;
                let removed: usize = self.counts.drain(..gone).sum();
                self.index = self.index.saturating_sub(removed);
                old.live.min(live).saturating_sub(overlap + 1).max(first)
            } else {
                first
            };
            self.counts.truncate((start - first) as usize);
            self.counts
                .resize((term.last_line() - first) as usize + 1, 0);
            hits(term, query, self.sensitive, start..=term.last_line(), |m| {
                self.counts[(m.start.line - first) as usize] += 1;
            });
            self.total = self.counts.iter().sum();
            self.version = Some(version);
        }
        self.matches.clear();
        self.current = None;
        self.top = Some(top);
        if self.total == 0 {
            self.index = 0;
            return;
        }
        self.index = self.index.min(self.total - 1);
        match step {
            Move::Next => self.index = (self.index + 1) % self.total,
            Move::Previous => self.index = (self.index + self.total - 1) % self.total,
            Move::First | Move::Refresh => {}
        }
        if step != Move::Refresh && !term.alt_screen() {
            let mut skipped = 0;
            let row = self
                .counts
                .iter()
                .position(|count| {
                    skipped += count;
                    skipped > self.index
                })
                .unwrap();
            top = (first + row as u64).min(live);
            scroll.anchor = (top < live).then_some(top);
            scroll.new_output &= scroll.anchor.is_some();
            self.top = Some(top);
        }
        let bottom = top + term.rows() as u64 - 1;
        let from = top.saturating_sub(overlap).max(first);
        let mut i: usize = self.counts[..(from - first) as usize].iter().sum();
        hits(
            term,
            query,
            self.sensitive,
            from..=bottom.saturating_add(overlap),
            |m| {
                if m.end.line >= top && m.start.line <= bottom {
                    if i == self.index {
                        self.current = Some(m);
                    }
                    self.matches.push(m);
                }
                i += 1;
            },
        );
    }
}

impl<P: Clone + Send + Sync + 'static> Xiu<P> {
    pub(super) fn open_find(&mut self) {
        if self.tab_visible()
            && self.surfaces.tabs.as_ref().is_some()
            && self.surfaces.owner().is_none()
        {
            self.cancel_pointer();
            self.cancel_composition();
            self.pointer.focus = Default::default();
            self.surfaces.find = Some(Find::default());
        }
    }

    pub(super) fn find_route(&self, route: TabKey, ctx: KeyContext) -> TabKey {
        if self.surfaces.find.is_some()
            && self.surfaces.owner().is_none()
            && ctx.shown
            && ctx.tab_front
            && !ctx.page
            && !ctx.exclusive
            && !matches!(
                route,
                TabKey::Switch
                    | TabKey::Select(_)
                    | TabKey::Console
                    | TabKey::Commands
                    | TabKey::NewTab
                    | TabKey::Toggle
                    | TabKey::Close
                    | TabKey::ResetScene
                    | TabKey::Control(_)
            )
        {
            TabKey::Find
        } else {
            route
        }
    }

    #[cfg(test)]
    fn refresh_find(&mut self) {
        let find = self.surfaces.find.as_mut().unwrap();
        self.surfaces
            .tabs
            .as_ref()
            .unwrap()
            .state
            .with(|s| find.refresh(s));
    }

    fn move_find(&mut self, step: Move) {
        if let (Some(find), Some(tab)) = (&mut self.surfaces.find, self.surfaces.tabs.as_ref()) {
            tab.state.with(|s| find.update(s, step));
        }
    }

    pub(super) fn find_ime(&mut self, event: &Ime) -> bool {
        let Some(find) = &mut self.surfaces.find else {
            return false;
        };
        find.clear_preedit();
        match event {
            Ime::Preedit(text, range) => {
                find.preedit.push_str(text);
                find.caret = preedit_caret(text, *range);
            }
            Ime::Commit(text) => {
                find.insert(text);
                self.move_find(Move::First);
            }
            _ => {}
        }
        true
    }

    pub(super) fn find_key(&mut self, key: &Stroke) {
        if !key.pressed {
            return;
        }
        let Some(find) = &mut self.surfaces.find else {
            self.open_find();
            return;
        };
        let logical = key.logical.as_str();
        let mods = key.mods;
        if key.repeat && !key.altgr && (mods.alt_key() || mods.control_key() || logical == "Insert")
        {
            return;
        }
        if logical == "Escape" {
            self.cancel_composition();
            self.surfaces.find = None;
            return;
        }
        // Wait for the IME commit, including the Enter that chooses it.
        if self.composing || logical == "Process" {
            return;
        }
        if logical == "Enter" {
            self.move_find(if mods.shift_key() {
                Move::Previous
            } else {
                Move::Next
            });
        } else if mods == ModifiersState::ALT && key.shortcut_letter("c", "KeyC") {
            find.sensitive = !find.sensitive;
            self.move_find(Move::First);
        } else if ((mods == ModifiersState::CONTROL
            || mods == (ModifiersState::CONTROL | ModifiersState::SHIFT))
            && key.shortcut_letter("v", "KeyV"))
            || (mods == ModifiersState::SHIFT && logical == "Insert")
        {
            if let Some(text) = self.clipboard.text() {
                find.insert(&text);
                self.move_find(Move::First);
            }
        } else if key.edit(&mut find.edit) {
            if matches!(logical, "Backspace" | "Delete") {
                find.limited = false;
                self.move_find(Move::First);
            }
        } else if ((!mods.control_key() && !mods.alt_key() && !mods.super_key()) || key.altgr)
            && let Some(text) = key.text.as_deref()
        {
            find.insert(text);
            self.move_find(Move::First);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tab::tests::Harness;
    use crate::window::tests::{stroke, ui};
    use xiu_pty::lifecycle::Kind;
    use xiu_term::Config;
    use xiu_term::select::{Point, SelKind};

    const NONE: ModifiersState = ModifiersState::empty();
    const SHIFT: ModifiersState = ModifiersState::SHIFT;
    const BOTH: ModifiersState = ModifiersState::CONTROL.union(SHIFT);

    fn press(x: &mut Xiu<()>, code: &str, logical: &str, mods: ModifiersState) {
        let mut key = stroke(code, logical);
        key.mods = mods;
        key.text = (logical.chars().count() == 1).then(|| logical.to_string());
        assert_eq!(x.route_stroke(&key, false, false), TabKey::Find);
        x.find_key(&key);
        key.mods = NONE;
        key.pressed = false;
        assert_eq!(x.route_stroke(&key, false, false), TabKey::Consumed);
    }

    #[test]
    fn find_keyboard_selects_and_replaces_complete_graphemes() {
        let h = Harness::new(Kind::Linux);
        let mut x = ui(h.tab);
        x.open_find();
        x.find_ime(&Ime::Commit("修 e\u{301}lan".into()));
        for (key, mods, expected) in [
            ("ArrowLeft", BOTH, "|⟦e\u{301}lan⟧"),
            ("界", NONE, "修 界|"),
            ("Backspace", ModifiersState::CONTROL, "修 |"),
            ("Home", SHIFT, "|⟦修 ⟧"),
            ("Delete", NONE, "Find |"),
        ] {
            press(&mut x, key, key, mods);
            assert!(
                x.surfaces.find.as_ref().unwrap().bar().contains(expected),
                "{key}"
            );
        }
        assert!(h.writes.try_recv().is_err());
    }

    #[test]
    fn incremental_search_navigates_history_and_wraps_in_both_directions() {
        let h = Harness::new(Kind::Linux);
        let mut x = ui(h.tab);
        let state = x.surfaces.tabs.as_ref().unwrap().state.clone();
        state.with(|s| {
            s.term.resize(8, 2);
            s.term.advance(b"ABC\r\nax\r\nab\r\nlive");
            s.term
                .select_start(Point { line: 3, col: 0 }, SelKind::Words);
        });
        press(&mut x, "KeyF", "F", BOTH);
        assert!(
            x.surfaces
                .find
                .as_ref()
                .unwrap()
                .bar()
                .starts_with("Find |  0/0")
        );
        press(&mut x, "KeyA", "a", NONE);
        assert_eq!(x.surfaces.find.as_ref().unwrap().total, 3);
        press(&mut x, "Enter", "Enter", SHIFT);
        assert_eq!(
            x.surfaces
                .find
                .as_ref()
                .unwrap()
                .current_match()
                .unwrap()
                .start
                .line,
            2
        );
        press(&mut x, "KeyB", "b", NONE);
        let find = x.surfaces.find.as_ref().unwrap();
        assert!(find.bar().contains("ab|  1/2  Alt+C case off"));
        assert_eq!(find.current_match().unwrap().start.line, 0);
        assert_eq!(state.with(|s| s.scroll.anchor), Some(0));
        for (mods, line, anchor) in [
            (NONE, 2, None),
            (NONE, 0, Some(0)),
            (SHIFT, 2, None),
            (SHIFT, 0, Some(0)),
        ] {
            press(&mut x, "Enter", "Enter", mods);
            assert_eq!(
                x.surfaces
                    .find
                    .as_ref()
                    .unwrap()
                    .current_match()
                    .unwrap()
                    .start
                    .line,
                line
            );
            assert_eq!(state.with(|s| s.scroll.anchor), anchor);
        }
        press(&mut x, "KeyC", "c", ModifiersState::ALT);
        let find = x.surfaces.find.as_ref().unwrap();
        assert!(find.bar().contains("ab|  1/1  Alt+C case on"));
        assert_eq!(find.current_match().unwrap().start.line, 2);
        press(&mut x, "Escape", "Escape", NONE);
        assert!(x.surfaces.find.is_none());
        assert_eq!(
            state.with(|s| s.term.selection_text()).as_deref(),
            Some("live")
        );
        assert_eq!(
            x.route_stroke(&stroke("KeyA", "a"), false, false),
            TabKey::Program
        );
        assert!(h.writes.try_recv().is_err());
    }

    #[test]
    fn find_owns_ime_and_edits_whole_graphemes() {
        let h = Harness::new(Kind::Linux);
        let mut x = ui(h.tab);
        let state = x.surfaces.tabs.as_ref().unwrap().state.clone();
        state.with(|s| s.term.advance("\x1b[?2027h👩‍👩‍👧👩‍💻e\u{301}".as_bytes()));
        x.open_find();
        x.ime_event(Ime::Preedit("👩".into(), None));
        assert!(
            x.surfaces
                .find
                .as_ref()
                .unwrap()
                .bar()
                .starts_with("Find 👩|  0/0")
        );
        assert!(x.surfaces.tabs.as_ref().unwrap().preedit.is_none());
        press(&mut x, "Enter", "Enter", NONE);
        x.ime_event(Ime::Commit("👩".into()));
        // Two women within one family occupy the same two columns.
        let find = x.surfaces.find.as_ref().unwrap();
        assert_eq!(find.total, 2);
        assert_eq!(
            find.matches.iter().map(|m| m.start.col).collect::<Vec<_>>(),
            [0, 2]
        );
        x.ime_event(Ime::Commit("‍💻e\u{301}".into()));
        let m = x.surfaces.find.as_ref().unwrap().current_match().unwrap();
        assert_eq!((m.start.col, m.end.col), (2, 4));
        press(&mut x, "ArrowLeft", "ArrowLeft", NONE);
        assert!(
            x.surfaces
                .find
                .as_ref()
                .unwrap()
                .bar()
                .starts_with("Find 👩‍💻|e\u{301}")
        );
        press(&mut x, "Delete", "Delete", NONE);
        assert_eq!(x.surfaces.find.as_ref().unwrap().edit.text(), "👩‍💻");
        press(&mut x, "Backspace", "Backspace", NONE);
        assert!(x.surfaces.find.as_ref().unwrap().matches.is_empty());
        assert!(x.surfaces.find.as_ref().unwrap().edit.text().is_empty());
        x.ime_event(Ime::Preedit("未".into(), None));
        press(&mut x, "Escape", "Escape", NONE);
        x.ime_event(Ime::Commit("未".into()));
        assert!(h.writes.try_recv().is_err());
    }

    #[test]
    fn find_refreshes_wrapped_edges_eviction_reflow_and_alternate_without_stealing_scroll() {
        let h = Harness::new(Kind::Linux);
        let mut x = ui(h.tab);
        let state = x.surfaces.tabs.as_ref().unwrap().state.clone();
        state.with(|s| {
            s.term = Term::new(Config {
                cols: 3,
                rows: 1,
                scrollback_rows: 4,
                ..Config::default()
            });
            s.term.advance(b"xxabc\r\nabc");
        });
        x.open_find();
        x.ime_event(Ime::Commit("abc".into()));
        let wrapped = Match {
            start: Point { line: 0, col: 2 },
            end: Point { line: 1, col: 1 },
        };
        assert_eq!(x.surfaces.find.as_ref().unwrap().matches, [wrapped]);
        state.with(|s| s.scroll.anchor = Some(1));
        x.refresh_find();
        assert_eq!(x.surfaces.find.as_ref().unwrap().matches, [wrapped]);
        state.with(|s| s.term.advance(b"\r\nabc\r\nxxa"));
        x.refresh_find();
        assert_eq!(x.surfaces.find.as_ref().unwrap().total, 3);
        assert_eq!(state.with(|s| s.scroll.anchor), Some(1));
        state.with(|s| s.term.advance(b"bc"));
        x.refresh_find();
        assert_eq!(x.surfaces.find.as_ref().unwrap().total, 3);
        assert!(x.surfaces.find.as_ref().unwrap().matches.is_empty());
        state.with(|s| {
            s.term.resize(6, 1);
            s.history_epoch += 1;
            s.scroll.clamp(&s.term);
        });
        x.refresh_find();
        assert_eq!(
            x.surfaces.find.as_ref().unwrap().total,
            state.with(|s| s.term.find_all("abc").len())
        );
        state.with(|s| s.term.advance(b"\x1b[?1049h\x1b[Habc"));
        x.refresh_find();
        assert_eq!(x.surfaces.find.as_ref().unwrap().total, 1);
        state.with(|s| s.term.advance(b"\x1b[?1049l"));
        x.refresh_find();
        assert_eq!(x.surfaces.find.as_ref().unwrap().total, 3);
    }

    #[test]
    fn find_keeps_paste_and_held_keys_local_until_release() {
        let h = Harness::new(Kind::Linux);
        let mut x = ui(h.tab);
        x.open_find();
        x.clipboard.writes = Some(vec!["a\nb".into()]);
        press(&mut x, "KeyV", "м", BOTH);
        assert_eq!(x.surfaces.find.as_ref().unwrap().edit.text(), "ab");
        assert!(x.surfaces.owner().is_none());
        let mut back = stroke("Backspace", "Backspace");
        for (repeat, text) in [(false, "a"), (true, "")] {
            back.repeat = repeat;
            assert_eq!(x.route_stroke(&back, false, false), TabKey::Find);
            x.find_key(&back);
            assert_eq!(x.surfaces.find.as_ref().unwrap().edit.text(), text);
        }
        press(&mut x, "Escape", "Escape", NONE);
        assert_eq!(x.route_stroke(&back, false, false), TabKey::Consumed);
        back.pressed = false;
        back.repeat = false;
        assert_eq!(x.route_stroke(&back, false, false), TabKey::Consumed);
        assert!(h.writes.try_recv().is_err());
    }

    #[test]
    fn long_queries_keep_the_caret_visible_and_limit_on_grapheme_boundaries() {
        let mut find = Find::default();
        find.insert(&"x".repeat(MAX_PASTE_CHARS - 1));
        find.insert("👩‍💻");
        let bar = find.bar();
        assert!(bar.starts_with(&format!("Find {}| (limit)", "x".repeat(20))));
        assert_eq!(find.edit.text().chars().count(), MAX_PASTE_CHARS - 1);
    }

    #[test]
    fn widgets_and_exclusive_input_precede_find_and_switching_drops_the_query() {
        let h = Harness::new(Kind::Linux);
        let mut x = ui(h.tab);
        let mut key = stroke("KeyF", "F");
        key.mods = BOTH;
        assert_eq!(x.route_stroke(&key, true, false), TabKey::Program);
        press(&mut x, "KeyF", "F", BOTH);
        x.open_menu();
        assert_eq!(x.route_stroke(&key, false, false), TabKey::Widget);
        x.switch_root();
        assert!(x.surfaces.find.is_none());
        assert_eq!(x.route_stroke(&key, false, false), TabKey::Root);
    }
}
