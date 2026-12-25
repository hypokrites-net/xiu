//! The adapter-facing data for one frame. Nothing here reads the writer,
//! key events, preedit, paste buffer, or any other source of un-echoed input.
use xiu_core::{
    grid::cell_origin,
    scene::{Camera, Grid, Point},
};
use xiu_term::access::Text;

pub(crate) struct Snapshot {
    /// The tab or the console. Root and the pages have a number that no terminal has.
    pub id: u64,
    #[allow(dead_code, reason = "adapter query surface")]
    pub title: String,
    pub content: Text,
    /// None where the text cannot scroll.
    pub reach: Option<Reach>,
    pub camera: Camera,
    pub grid: Grid,
}

/// Where the rows shown are among all there are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Reach {
    pub first: u64,
    pub shown: u64,
    pub total: u64,
}

impl Reach {
    pub fn of(term: &xiu_term::Term, top: u64) -> Option<Self> {
        let (first, shown) = (term.first_line(), term.rows() as u64);
        let total = term.line_of(0, 0) + shown - first;
        (!term.alt_screen() && total > shown).then_some(Self {
            first: top.saturating_sub(first),
            shown,
            total,
        })
    }
}

// What a screen reader's provider asks of the model. Not every system's asks for all of it.
#[allow(dead_code, reason = "adapter query surface")]
impl Snapshot {
    pub const ROLE: &'static str = "terminal";

    /// Physical client pixels, bounding the full glyph even for a hit on its spacer.
    pub fn rectangle(&self, offset: usize) -> Option<(Point, Point)> {
        let (row, col, width) = self.content.cell(offset)?;
        let grid = self.grid;
        let origin = cell_origin(row, col, grid.cell, grid.margins);
        self.camera
            .project_area(origin, (width as u32 * grid.cell.width, grid.cell.height))
    }

    pub fn hit(&self, point: Point) -> Option<usize> {
        let (row, col) = self.camera.cell_at(point, self.grid)?;
        self.content.offset(row, col)
    }
}

#[derive(PartialEq, Eq)]
pub(crate) enum Event {
    TextInserted { at: usize, text: String },
    TextRemoved { at: usize, count: usize },
    CaretMoved,
    SelectionChanged,
    FocusChanged(Option<u64>),
    Bell,
    MuchOutput(&'static str),
}

pub(crate) const MAX_EVENTS: usize = 16;
pub(crate) const MAX_BYTES: usize = 4096;

/// Compare final visible text once per frame. Offsets apply in delivery
/// order. Reserve space for a caret move, a selection change and one bell.
pub(crate) fn changes(before: &Text, after: &Text, events: &mut Vec<Event>) {
    let mut budget = MAX_BYTES;
    let mut base = 0;
    let mut edit = |old: &str, new: &str| {
        let prefix = old
            .chars()
            .zip(new.chars())
            .take_while(|(a, b)| a == b)
            .count();
        let skip = old.char_indices().nth(prefix).map_or(old.len(), |(i, _)| i);
        let (old, new) = (&old[skip..], &new[skip..]);
        let suffix = old
            .chars()
            .rev()
            .zip(new.chars().rev())
            .take_while(|(a, b)| a == b)
            .map(|(a, _)| a.len_utf8())
            .sum::<usize>();
        let removed = &old[..old.len() - suffix];
        let inserted = &new[..new.len() - suffix];
        let needed = usize::from(!removed.is_empty()) + usize::from(!inserted.is_empty());
        if events.len() + needed > MAX_EVENTS - 3 || removed.len() + inserted.len() > budget {
            return false;
        }
        budget -= removed.len() + inserted.len();
        let at = base + prefix;
        if !removed.is_empty() {
            events.push(Event::TextRemoved {
                at,
                count: removed.chars().count(),
            });
        }
        if !inserted.is_empty() {
            events.push(Event::TextInserted {
                at,
                text: inserted.to_owned(),
            });
        }
        base = at + new.chars().count() + 1;
        true
    };
    let (old, new) = (&before.text, &after.text);
    let scrolled = before
        .live_top
        .zip(after.live_top)
        .is_some_and(|(a, b)| b.saturating_sub(a) >= MAX_EVENTS as u64);
    let complete = if scrolled {
        false
    } else if old == new {
        true
    } else if old.split('\n').count() == new.split('\n').count() {
        old.split('\n')
            .zip(new.split('\n'))
            .all(|(a, b)| edit(a, b))
    } else {
        edit(old, new)
    };
    if !complete {
        events.clear();
        events.push(Event::MuchOutput("much output"));
    }
    if before.caret != after.caret {
        events.push(Event::CaretMoved);
    }
    if before.selection != after.selection {
        events.push(Event::SelectionChanged);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use xiu_core::{
        grid::{CellSize, Margins},
        scene::Pose,
    };
    use xiu_term::{Config, Term};

    #[test]
    fn pixels_follow_wide_clusters_and_margins() {
        let mut t = Term::new(Config::default());
        t.advance("a界e\u{301}".as_bytes());
        let view = Snapshot {
            id: 1,
            title: String::new(),
            content: t.accessible(0),
            reach: Reach::of(&t, 0),
            camera: Camera::new((800, 500), Pose::FLAT).unwrap(),
            grid: Grid {
                cell: CellSize {
                    width: 8,
                    height: 16,
                },
                margins: Margins::even(10),
                cols: 80,
                rows: 24,
            },
        };
        assert_eq!(view.rectangle(1), Some(((18., 10.), (34., 26.))));
        assert_eq!(view.hit((32., 14.)), Some(1));
        assert_eq!(view.rectangle(3), view.rectangle(2));
        assert_eq!(view.hit((9., 12.)), None);
        assert_eq!(view.rectangle(10000), None);
    }

    #[test]
    fn identical_rows_scrolling_past_still_announce_a_flood() {
        let mut t = Term::new(Config {
            cols: 5,
            rows: 2,
            ..Default::default()
        });
        t.advance(b"x\r\n");
        let before = t.accessible(0);
        t.advance(&b"x\r\n".repeat(100));
        let after = t.accessible(t.line_of(0, 0));
        assert_eq!(before.text, after.text);
        let mut events = Vec::new();
        changes(&before, &after, &mut events);
        assert!(matches!(&events[..], [Event::MuchOutput("much output")]));
    }

    #[test]
    fn successive_edits_use_scalar_offsets_in_the_updated_text() {
        let mut t = Term::new(Config {
            cols: 10,
            rows: 2,
            ..Default::default()
        });
        t.advance("界x\r\nabc".as_bytes());
        let before = t.accessible(0);
        t.advance("\x1b[H界e\u{301}\r\nab!".as_bytes());
        let mut events = Vec::new();
        changes(&before, &t.accessible(0), &mut events);
        assert!(matches!(&events[..],[
            Event::TextRemoved{at:1,count:1},
            Event::TextInserted{at:1,text:first},
            Event::TextRemoved{at:6,count:1},
            Event::TextInserted{at:6,text:last},
            Event::CaretMoved
        ] if first=="e\u{301}" && last=="!"));
    }

    #[test]
    fn floods_discard_partial_edits_by_count_and_utf8_bytes() {
        for output in ["a\r\n".repeat(20), "界".repeat(1600)] {
            let mut t = Term::new(Config {
                rows: 24,
                cols: 1000,
                ..Default::default()
            });
            let old = t.accessible(0);
            t.advance(output.as_bytes());
            let new = t.accessible(t.line_of(0, 0));
            let mut events = Vec::new();
            changes(&old, &new, &mut events);
            assert!(matches!(
                &events[..],
                [Event::MuchOutput("much output"), Event::CaretMoved]
            ));
            assert!(events.len() <= MAX_EVENTS);
        }
    }
}
