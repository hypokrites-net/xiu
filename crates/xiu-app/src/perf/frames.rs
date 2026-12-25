//! Feed deterministic PTY reads between input and paint. Only the selected
//! tab paints, even when several tabs have output waiting on each turn.
use super::*;
use xiu_perf::Workload::*;
use xiu_render::{TermExtras, headless::Headless};
use xiu_term::input::{Key, KeyInput, encode_key};
use xiu_term::scrollback::{Budget, ROWS_MAX, TOTAL_MAX};

pub(super) struct Session {
    work: Workload,
    renderer: Headless,
    tabs: Vec<Term>,
    active: usize,
    input: Outbox,
    reads: [Vec<u8>; 2],
    frames: usize,
    parsed: usize,
    hits: usize,
    peak: usize,
}

fn redraw(cols: usize, rows: usize, ch: char) -> Vec<u8> {
    let mut s = String::from("\x1b[?2026h");
    for y in 1..=rows {
        s.push_str(&format!("\x1b[{y};1H\x1b[38;2;{y};128;200m"));
        s.extend(std::iter::repeat_n(ch, cols));
    }
    s.push_str("\x1b[?2026l");
    s.into_bytes()
}

impl Session {
    pub fn open(work: Workload) -> Self {
        let (cols, rows) = if work == Fullscreen {
            (240, 67)
        } else {
            (120, 40)
        };
        Self::new(work, cols, rows, ROWS_MAX)
    }

    fn new(work: Workload, cols: usize, rows: usize, history: usize) -> Self {
        let count = match work {
            Busy => 4,
            Switch => 10,
            _ => 1,
        };
        let budget = Budget::for_tabs(TOTAL_MAX);
        let mut tabs = Vec::new();
        for i in 0..count {
            let mut term = Term::new(Config {
                cols,
                rows,
                scrollback_rows: history,
                budget: Some(budget.clone()),
                ..Default::default()
            });
            if matches!(work, Switch | Search | Resize) {
                let line = format!("tab{i} needle {}\r\n", "log ".repeat((cols - 14) / 4));
                let data = line.repeat(history + rows);
                for chunk in data.as_bytes().chunks(READ_CHUNK) {
                    term.advance(chunk);
                }
                assert_eq!(term.scrollback().len(), history);
            }
            if work == Fullscreen {
                term.advance(b"\x1b[?1049h");
            }
            tabs.push(term);
        }
        let reads = match work {
            Fullscreen => ['A', 'B'].map(|c| redraw(cols, rows, c)),
            Dense | Busy => ['a', 'b'].map(|ch| {
                let text = format!("\x1b[35m{ch}界🙂\x1b[0m").repeat(cols / 5);
                format!("{text}\r\n")
                    .repeat(if work == Busy { 4 } else { rows })
                    .into_bytes()
            }),
            Search => ["needle", "other"].map(|s| format!("new {s}\r\n").into_bytes()),
            _ => Default::default(),
        };
        let mut renderer = Headless::open();
        let first = renderer.prepare(&tabs[0], 1, &TermExtras::default());
        renderer.submit(first);
        Self {
            work,
            renderer,
            tabs,
            active: 0,
            input: Outbox::new(),
            reads,
            frames: 0,
            parsed: 0,
            hits: 0,
            peak: 0,
        }
    }

    pub fn run(&mut self, frames: usize) -> io::Result<()> {
        let _run = xiu_perf::span("run.frames");
        let mut pending = std::collections::VecDeque::with_capacity(self.tabs.len());
        for i in 0..frames {
            let latency = xiu_perf::span(self.work.latency());
            let read = &self.reads[i % 2];
            let mut matches = Vec::new();
            // One PTY read per producing tab is ready on this turn. The key
            // waits in the real outbox while we drain any background output.
            match self.work {
                Busy => pending.extend((1..self.tabs.len()).map(|tab| (tab, read))),
                Fullscreen | Dense | Search => pending.push_back((0, read)),
                _ => {}
            }
            let mut queued = pending.iter().map(|(_, data)| data.len()).sum::<usize>();
            if matches!(self.work, Echo | Busy) {
                let key = KeyInput::plain(Key::Char('x'));
                let encoded = {
                    let _encode = xiu_perf::span("input.encode");
                    encode_key(&key, &self.tabs[0].input_modes()).unwrap()
                };
                if self.input.key(&encoded) != Admit::Queued {
                    return Err(io::Error::other("key refused"));
                }
                queued = queued.max(self.input.input_bytes());
            }
            let mut bytes = 0;
            for (tab, data) in pending.drain(..) {
                self.tabs[tab].advance(data);
                bytes += data.len();
            }
            match self.work {
                Echo | Busy => {
                    let Some(Action::Write(echo)) = self.input.next_action() else {
                        return Err(io::Error::other("missing echo"));
                    };
                    self.tabs[0].advance(&echo);
                    bytes += echo.len();
                }
                Fullscreen | Dense => {}
                Search => {
                    let _search = xiu_perf::span("term.search");
                    matches = self.tabs[0].find_all(if i % 2 == 0 { "needle" } else { "tab0" });
                    self.hits += matches.len();
                }
                Switch => self.active = (self.active + 1) % self.tabs.len(),
                Resize => {
                    let _resize = xiu_perf::span("term.resize");
                    let term = &mut self.tabs[0];
                    if i % 2 == 0 {
                        term.resize(term.cols() - 4, term.rows() - 1);
                    } else {
                        term.resize(term.cols() + 4, term.rows() + 1);
                    }
                }
            }
            let term = &self.tabs[self.active];
            if term.synchronized_update().is_some() {
                return Err(io::Error::other("unfinished synchronized update"));
            }
            let extras = TermExtras {
                matches: &matches,
                ..Default::default()
            };
            let prepared = self.renderer.prepare(term, self.active as u64 + 1, &extras);
            drop(latency);
            self.renderer.submit(prepared);
            self.frames += 1;
            self.parsed += bytes;
            self.peak = self.peak.max(queued);
            xiu_perf::counter("queue.bytes", queued as u64);
            xiu_perf::counter("frame.bytes", bytes as u64);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use xiu_term::cell::Color;

    fn row(term: &Term, y: usize) -> String {
        let mut text = String::new();
        term.row_text(
            term.line_of(y, 0),
            0..term.cols(),
            &xiu_term::select::NoSubst,
            &mut text,
        );
        text
    }

    #[test]
    fn small_sessions_parse_and_draw_the_expected_screens() {
        for work in Workload::ALL {
            let mut s = Session::new(work, 20, 5, 16);
            s.run(3).unwrap();
            assert_eq!(s.frames, 3);
            let term = &s.tabs[s.active];
            match work {
                Echo | Busy => {
                    assert_eq!(row(term, 0), "xxx");
                    assert_eq!(s.input.input_bytes(), 0);
                    if work == Busy {
                        assert_eq!(s.tabs.len(), 4);
                        for tab in &s.tabs[1..] {
                            assert_eq!(row(tab, 3), "a界🙂".repeat(4));
                            assert_eq!(tab.scrollback().len(), 8);
                        }
                        assert_eq!(s.parsed, 3 + 9 * 4 * (4 * 17 + 2));
                        assert_eq!(s.peak, 3 * 4 * (4 * 17 + 2));
                    } else {
                        assert_eq!((s.tabs.len(), s.parsed, s.peak), (1, 3, 1));
                    }
                }
                Fullscreen => {
                    assert!(term.alt_screen());
                    assert!(term.synchronized_update().is_none());
                    for y in 0..5 {
                        assert_eq!(row(term, y), "A".repeat(20));
                        assert!(
                            term.row_cells(y)
                                .iter()
                                .all(|c| c.fg == Color::rgb(y as u8 + 1, 128, 200))
                        );
                    }
                    assert_eq!(s.parsed, 3 * redraw(20, 5, 'A').len());
                    assert_eq!(s.peak, s.parsed / 3);
                }
                Dense => {
                    assert_eq!(row(term, 3), "a界🙂".repeat(4));
                    assert_eq!(term.row_cells(3)[1].fg, Color::indexed(5));
                    assert_eq!(s.parsed, 3 * 5 * (4 * 17 + 2));
                    assert_eq!(term.scrollback().len(), 11);
                }
                Search => {
                    assert_eq!(row(term, 3), "new needle");
                    assert_eq!(term.scrollback().len(), 16);
                    assert_eq!(s.parsed, 35);
                    assert_eq!(s.hits, 20 + 18 + 19);
                }
                Switch => {
                    assert_eq!(s.tabs.len(), 10);
                    assert!(s.tabs.iter().all(|t| t.scrollback().len() == 16));
                    assert!(row(term, 0).starts_with("tab3 needle"));
                    assert_eq!(s.parsed, 0);
                }
                Resize => {
                    assert_eq!((term.cols(), term.rows()), (16, 4));
                    assert_eq!(term.scrollback().len(), 16);
                    assert!(row(term, 0).starts_with("tab0 needle"));
                    assert_eq!(s.parsed, 0);
                }
            }
        }
    }
}
