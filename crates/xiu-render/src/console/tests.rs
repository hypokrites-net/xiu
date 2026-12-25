use super::*;
use xiu_term::Config;

const SIZE: (u32, u32) = (160, 89);
const LOOK: CellLook = CellLook {
    identity: 1,
    cursor_visible: true,
    blink_on: true,
};

fn term() -> Term {
    Term::new(Config {
        rows: 3,
        cols: 12,
        cursor_shape: CursorShape::Block,
        cursor_blink: true,
        programs_may_blink: true,
        ..Config::default()
    })
}

fn capture(term: &Term) -> Painted {
    Painted::capture(term, LOOK, SIZE, 1.)
}

fn changed(last: &Painted, term: &Term) -> Repaint {
    damage_plan(Some(last), term, LOOK, SIZE, 1.)
}

#[test]
fn unchanged_rows_skip_and_wrapping_damage_uses_inequality() {
    let mut t = term();
    let last = capture(&t);
    assert_eq!(changed(&last, &t), Repaint::None);
    // Return the cursor to its starting position so only the edited row counts.
    t.advance(b"\x1b[2;4Hq\x1b[H");
    assert_eq!(changed(&last, &t), Repaint::Rows(vec![1]));
    let mut last = capture(&t);
    last.rows[2] = u32::MAX;
    assert_eq!(changed(&last, &t), Repaint::Rows(vec![2]));
    let last = capture(&t);
    t.advance(b"\x1b[31m"); // Parser activity alone changes no pixels.
    assert_eq!(changed(&last, &t), Repaint::None);
}

#[test]
fn a_live_log_scroll_reuses_the_rows_above_the_new_line() {
    let mut t = term();
    t.advance(b"\x1b[?25lone\r\ntwo\r\nthree");
    let last = capture(&t);
    t.advance(b"\r\nfour");
    let repaint = changed(&last, &t);
    assert_eq!(repaint.rows(t.rows()).collect::<Vec<_>>(), [2]);
}

#[test]
fn selection_damage_follows_only_changed_spans_across_history_and_live_rows() {
    use crate::TermExtras;
    use xiu_term::select::{Point, SelKind};

    let mut t = term();
    t.advance(b"one\r\ntwo\r\nthree\r\nfour\r\nfive");
    let view = Viewport::new(
        &t,
        TermExtras {
            scroll_top: Some(1),
            ..Default::default()
        },
    );
    assert_eq!(view.history_rows, 1);
    let snapshot = |t: &Term| Painted::capture_view(t, LOOK, SIZE, 1., view);
    let changed = |last: &Painted, t: &Term| {
        view_damage(
            Some(last),
            t,
            LOOK,
            SIZE,
            1.,
            view,
            &mut RowCache::default(),
        )
    };
    let before = snapshot(&t);
    t.select_start(Point { line: 1, col: 1 }, SelKind::Chars);
    t.select_extend(Point { line: 2, col: 1 });
    assert_eq!(changed(&before, &t), Repaint::Rows(vec![0, 1]));
    let selected = snapshot(&t);
    assert_eq!(changed(&selected, &t), Repaint::None);
    t.select_extend(Point { line: 2, col: 3 });
    assert_eq!(changed(&selected, &t), Repaint::Rows(vec![1]));
    t.select_start(Point { line: 3, col: 1 }, SelKind::Chars);
    assert_eq!(changed(&selected, &t), Repaint::Rows(vec![0, 1, 2]));
    t.clear_selection();
    assert_eq!(changed(&selected, &t), Repaint::Rows(vec![0, 1]));
}

#[test]
fn find_damage_is_limited_to_visible_matches_and_old_and_new_focus() {
    use crate::TermExtras;
    let mut t = term();
    t.advance(b"a\r\na\r\n-\r\na\r\na");
    let matches = t.find_all("a");
    let mut extras = TermExtras {
        scroll_top: Some(1),
        matches: &matches,
        current_match: Some(matches[1]),
        ..Default::default()
    };
    let last = Painted::capture_view(&t, LOOK, SIZE, 1., Viewport::new(&t, extras));
    assert_eq!(last.matches, matches[1..3]);
    let damage = |extras| {
        view_damage(
            Some(&last),
            &t,
            LOOK,
            SIZE,
            1.,
            Viewport::new(&t, extras),
            &mut RowCache::default(),
        )
    };
    assert_eq!(damage(extras), Repaint::None);
    extras.current_match = Some(matches[2]);
    assert_eq!(damage(extras), Repaint::Rows(vec![0, 2]));
    extras.current_match = None;
    extras.matches = &[];
    assert_eq!(damage(extras), Repaint::Rows(vec![0, 2]));
    extras.times = Some(0);
    assert_eq!(damage(extras), Repaint::All);
}

#[test]
fn times_follow_the_first_ink_from_live_rows_to_history() {
    use crate::TermExtras;
    let mut t = term();
    t.advance_at(123, b"first\r\ntwo");
    t.advance_at(456, b"!\r\nthree\r\nfour");
    let extras = TermExtras {
        scroll_top: Some(0),
        times: Some(0),
        ..Default::default()
    };
    let view = Viewport::new(&t, extras);
    assert_eq!(view.history_rows, 1);
    let last = Painted::capture_view(&t, LOOK, SIZE, 1., view);
    assert_eq!(last.arrivals, [123, 123, 456]);
    // Replace the second row with the same glyphs but a later timestamp.
    // The live-to-history migration compares expanded ink, which is identical.
    t.advance_at(789, b"\x1b[H\x1b[2Ktwo!\x1b[3;5H\r\nfive");
    let view = Viewport::new(&t, extras);
    assert_eq!(view.history_rows, 2);
    assert_eq!(view.arrival(&t, 1), 789);
    assert_eq!(
        view_damage(
            Some(&last),
            &t,
            LOOK,
            SIZE,
            1.,
            view,
            &mut RowCache::default()
        ),
        Repaint::Rows(vec![1])
    );
}

#[test]
fn cursor_damages_old_and_new_rows_for_each_visible_change() {
    let mut t = term();
    t.advance(b"\x1b[3;5H");
    let last = capture(&t);
    t.advance(b"\x1b[1;8H");
    assert_eq!(changed(&last, &t), Repaint::Rows(vec![0, 2]));
    for sequence in [
        b"\x1b[1;2H".as_slice(),
        b"\x1b[4 q",
        b"\x1b[?25l",
        b"\x1b[?25h",
    ] {
        let last = capture(&t);
        t.advance(sequence);
        assert_eq!(changed(&last, &t), Repaint::Rows(vec![0]), "{sequence:?}");
    }
    let last = capture(&t);
    for (look, expected) in [
        (
            CellLook {
                cursor_visible: false,
                ..LOOK
            },
            Repaint::Rows(vec![0]),
        ),
        (
            CellLook {
                blink_on: false,
                ..LOOK
            },
            Repaint::None,
        ),
    ] {
        assert_eq!(damage_plan(Some(&last), &t, look, SIZE, 1.), expected);
    }
}

#[test]
fn screen_and_scheme_changes_repaint_all() {
    for sequence in [
        b"\x1b[?1049h".as_slice(),
        b"\x1b[2J\r\n", // a whole-screen edit followed by a scroll in the same advance
        b"\x1b]4;251;#417530\x07",
        b"\x1b]10;#ccbb44\x07",
        b"\x1b]11;#112233\x07",
        b"\x1b]11;#000000\x07", // the theme's own colour, now over a scheme
        b"\x1b]12;#334455\x07",
        b"\x1b[?5h",
    ] {
        let mut t = term();
        t.advance(b"1\r\n2\r\n3");
        let last = capture(&t);
        t.advance(sequence);
        assert_eq!(changed(&last, &t), Repaint::All, "{sequence:?}");
    }
    // back to the colours of the start
    for (set, reset) in [
        (&b"\x1b]4;251;#417530\x07"[..], &b"\x1b]104\x07"[..]),
        (b"\x1b]4;251;#417530\x07", b"\x1b]104;251\x07"),
        (b"\x1b]10;#ccbb44\x07", b"\x1b]110\x07"),
        (b"\x1b]11;#112233\x07", b"\x1b]111\x07"),
        (b"\x1b]12;#334455\x07", b"\x1b]112\x07"),
    ] {
        let mut t = term();
        t.advance(set);
        let last = capture(&t);
        t.advance(reset);
        assert_eq!(changed(&last, &t), Repaint::All, "{reset:?}");
    }
    let mut t = term();
    t.advance(b"\x1b[?5h");
    let mut before = capture(&t);
    // Compare DECSCNM itself even if the parser also marked the screen.
    before.surface.reverse = false;
    assert_eq!(changed(&before, &t), Repaint::All);
}

#[test]
fn new_console_tab_grid_viewport_and_scale_repaint_all() {
    let mut t = term();
    let last = capture(&t);
    assert_eq!(damage_plan(None, &t, LOOK, SIZE, 1.), Repaint::All);
    for (look, size, scale) in [
        (
            CellLook {
                identity: 2,
                ..LOOK
            },
            SIZE,
            1.,
        ),
        (LOOK, (SIZE.0 + 1, SIZE.1), 1.),
        (LOOK, SIZE, 1.5),
    ] {
        assert_eq!(
            damage_plan(Some(&last), &t, look, size, scale),
            Repaint::All
        );
    }
    t.resize(7, 3);
    assert_eq!(changed(&last, &t), Repaint::All);
}

#[test]
fn row_bands_meet_without_repainting_padding_or_scissoring_past_target() {
    assert_eq!(row_band(0, 3, 7, 29), 3..10);
    assert_eq!(row_band(1, 3, 7, 29), 10..17);
    assert_eq!(row_band(2, 3, 7, 29), 17..24);
    assert_eq!(row_band(3, 3, 7, 29), 24..29);
    assert_eq!(row_band(4, 3, 7, 29), 29..29);
}

#[test]
fn seeded_incremental_frames_equal_a_full_rebuild_cell_for_cell() {
    use crate::TermExtras;
    use crate::cells::{CellInstance, CellLayers, Grid};
    use xiu_core::grid::{CellSize, Margins};
    use xiu_term::select::{Point, SelKind};

    let cell = CellSize {
        width: 8,
        height: 16,
    };
    let mut grid = Grid::flat(cell, 1.);
    grid.margins = Margins::even(3);
    let mut t = term();
    t.advance("old\r\n\x1b[41;4mA界e\u{301}\x1b[0m\r\nline".as_bytes());
    let mut last = None;
    type RowFrame = [Vec<(CellInstance, Option<String>)>; 3];
    let mut rows: Vec<RowFrame> = Vec::new();
    let mut history = RowCache::default();
    let mut history_epoch = 0;
    let mut scroll_top = None;
    let mut seed = 0x1686_5eed_u32;
    let mut random = |limit: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed as usize % limit
    };
    for step in 0..600 {
        let row = random(t.rows());
        let col = random(t.cols());
        match random(16) {
            0..=2 => {
                let edit = ["x", "界", "e\u{301}", "\x1b[K", "\x1b[9;44ma\x1b[0m"][random(5)];
                t.advance(format!("\x1b[{};{}H{edit}", row + 1, col + 1).as_bytes());
            }
            3..=5 => {
                let bottom = t.rows();
                t.advance(format!("\x1b[{bottom};1H\r\nline-{step}").as_bytes());
            }
            6 => t.advance(b"\x1b[S"),
            7 => t.advance(b"\x1b[T"),
            8 => {
                t.resize(2 + random(20), 1 + random(8));
                history_epoch += 1;
            }
            9 => t.advance(format!("\x1b]4;1;#{:06x}\x07", random(1 << 24)).as_bytes()),
            10 => t.advance(if random(2) == 0 {
                b"\x1b[?5h"
            } else {
                b"\x1b[?5l"
            }),
            11 => {
                t.select_start(
                    Point {
                        line: t.line_of(row, 0),
                        col,
                    },
                    SelKind::Chars,
                );
                t.select_extend(Point {
                    line: t.line_of(random(t.rows()), 0),
                    col: random(t.cols()),
                });
            }
            12 => t.clear_selection(),
            13 => scroll_top = (random(2) == 0).then(|| t.scrollback().first_abs()),
            14 => t.advance(b"\x1b[2J\r\n"),
            _ => t.advance(if random(2) == 0 {
                b"\x1b[?1049h"
            } else {
                b"\x1b[?1049l"
            }),
        }
        let look = CellLook {
            blink_on: random(2) == 0,
            ..LOOK
        };
        let view = Viewport::new(
            &t,
            TermExtras {
                scroll_top,
                history_epoch,
                ..Default::default()
            },
        );
        let size = (
            t.cols() as u32 * cell.width + 6,
            t.rows() as u32 * cell.height + 6,
        );
        let repaint = view_damage(last.as_ref(), &t, look, size, 1., view, &mut history);
        let mut build = |r| {
            let source = history.visible(&t, look.identity, view, r);
            let mut layers = CellLayers::default();
            grid.prepare(&t, r, look, view, source, &mut String::new(), &mut layers);
            let resolve = |items: Vec<CellInstance>| {
                items
                    .into_iter()
                    .map(|q| {
                        let text = q.glyph.map(|g| {
                            g.visible_text(&t, Some(source), "", &mut String::new())
                                .to_owned()
                        });
                        (q, text)
                    })
                    .collect::<Vec<_>>()
            };
            [layers.back, layers.text, layers.front].map(resolve)
        };
        rows.resize_with(t.rows(), Default::default);
        let up = repaint.scroll();
        rows.rotate_left(up);
        if up != 0 {
            for (row, layers) in rows[..t.rows() - up].iter_mut().enumerate() {
                for (quad, _) in layers.iter_mut().flatten() {
                    quad.rect[1] -= (up as u32 * cell.height) as f32;
                    if let Some(g) = &mut quad.glyph {
                        g.row = row;
                    }
                }
            }
        }
        for r in repaint.rows(t.rows()) {
            rows[r] = build(r);
        }
        for (r, actual) in rows.iter().enumerate() {
            assert_eq!(*actual, build(r), "seed step {step}, row {r}, {repaint:?}");
        }
        last = Some(Painted::capture_view(&t, look, size, 1., view));
    }
}

#[test]
fn panel_identity_maps_every_clip_corner_to_the_target_corner() {
    let camera = Camera::new(SIZE, Pose::FLAT).unwrap();
    let bytes = PanelUniform::new(&camera).bytes();
    let words: Vec<_> = bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|word| f32::from_le_bytes(*word))
        .collect();
    let apply = |offset: usize, v: [f32; 4]| -> [f32; 4] {
        std::array::from_fn(|r| (0..4).map(|c| words[offset + c * 4 + r] * v[c]).sum())
    };
    for x in [-1., 1.] {
        for y in [-1., 1.] {
            let [cx, cy, z, w] = apply(0, apply(16, [x, y, 0., 1.]));
            assert_eq!([cx, cy, w], [x, y, 1.]);
            assert!((0.0..1.0).contains(&z));
        }
    }
}
