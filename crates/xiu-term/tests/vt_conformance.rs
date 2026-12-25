//! Our own probes in the groups of vttest, see docs/CAPABILITIES.md. No external terminal required.
use xiu_term::cell::{Color, flags};
use xiu_term::input::{Key, KeyInput, Keypad, Named, encode_key};
use xiu_term::{Config, LineSize, Term};

fn screen(cols: usize, rows: usize) -> Term {
    Term::new(Config {
        cols,
        rows,
        // Off in the window: checksums_are_refused_unless_the_embedder_asks.
        screen_checksums: true,
        ..Config::default()
    })
}

// Exercise both the bulk parser and incomplete escape/string states across reads.
fn replay(cols: usize, rows: usize, bytes: &[u8], replies: &[u8], check: impl Fn(&Term)) {
    for size in [bytes.len(), 1] {
        let mut t = screen(cols, rows);
        for chunk in bytes.chunks(size) {
            t.advance(chunk);
        }
        assert_eq!(t.take_replies(), replies, "read size {size}");
        check(&t);
    }
}

#[test]
fn wrap_waits_for_a_printable_even_across_reports() {
    for (cols, text, last) in [(4, "abcd", 'd'), (7, "1234567", '7')] {
        for wrap in [true, false] {
            let mode = if wrap { 'h' } else { 'l' };
            let bytes = format!("\x1b[?7{mode}{text}\x1b[6n\x1b[1mX\x1b[6n");
            let end = if wrap {
                "2;2".into()
            } else {
                format!("1;{cols}")
            };
            let reply = format!("\x1b[1;{cols}R\x1b[{end}R");
            replay(cols, 3, bytes.as_bytes(), reply.as_bytes(), |t| {
                assert_eq!(t.row(0).wrapped(), wrap);
                let edge = &t.row_cells(0)[cols - 1];
                assert_eq!(edge.ch, if wrap { last } else { 'X' } as u32);
                let x = if wrap { &t.row_cells(1)[0] } else { edge };
                assert_eq!(x.flags, flags::BOLD);
                assert_eq!(x.ch, 'X' as u32);
            });
        }
    }
}

#[test]
fn origin_relative_reports_and_absolute_margins() {
    for (top, bottom, col) in [(2, 5, 3), (4, 6, 8)] {
        let height = bottom - top + 1;
        let input = format!(
            "\x1b[{top};{bottom}r\x1b[?6h\x1b[99;{col}HX\x1b[6n\x1b[?6n\x1bP$qr\x1b\\\
             \x1b[99A\x1b[6n\x1b[?6l\x1b[6n"
        );
        let next = col + 1;
        let replies = format!(
            "\x1b[{height};{next}R\x1b[?{height};{next};1R\x1bP1$r{top};{bottom}r\x1b\\\
             \x1b[1;{next}R\x1b[1;1R"
        );
        replay(10, 7, input.as_bytes(), replies.as_bytes(), |t| {
            assert_eq!(t.row_cells(bottom - 1)[col - 1].ch, 'X' as u32);
        });
    }
}

#[test]
fn rectangular_fill_uses_pen_and_origin_without_moving_the_cursor() {
    let input = b"abcdef\r\nghijkl\r\nmnopqr\r\nstuvwx\x1b[2;3r\x1b[?69h\x1b[2;5s\
                  \x1b[81;1;1;1;1$x\x1b[?6h\x1b[1;4HZ\x1b[1;32;45m\x1b[88;1;2;99;99$x\
                  \x1b[6nY\x1b[6n";
    replay(6, 4, input, b"\x1b[1;4R\x1b[2;2R", |t| {
        assert_eq!(t.screen_lines(), ["Qbcdef", "ghXXXl", "mYXXXr", "stuvwx"]);
        assert_eq!(t.scrollback().len(), 0);
        let cell = t.row_cells(1)[2];
        assert_eq!(cell.flags, flags::BOLD);
        assert_eq!((cell.fg, cell.bg), (Color::indexed(2), Color::indexed(5)));
    });
}

#[test]
fn rectangular_fill_and_erase_handle_defaults_and_invalid_parameters() {
    let input = b"\x1b[233$x\x1b[31;44m\x1b[65;1;1;1;2$x\x1b[m\
                  \x1b[0;2;2;2;2$x\x1b[127;1;1;2;4$x\x1b[65;2;3;1;2$x\
                  \x1b[4m\x1b[1;2;1;2$z";
    replay(4, 2, input, b"", |t| {
        assert_eq!(t.screen_lines(), ["A éé", "é éé"]);
        let cell = t.row_cells(0)[1];
        assert_eq!(cell.flags, 1 << flags::UL_SHIFT);
        assert_eq!((cell.fg, cell.bg), (Color::indexed(1), Color::indexed(4)));
    });
}

#[test]
fn rectangular_erase_respects_protection_and_splits_wide_pairs() {
    let setup = "\x1b[3;36m界\x1b[1\"q界\x1b[0\"q界\r\n\x1b[1\"q界\x1b[0\"qAB界\x1b[0;45m";
    for (operation, expected) in [
        ("1;2;2;5${", ["  界", "界"]),
        ("1;2;2;5$z", ["", ""]),
        ("88;1;2;2;5$x", [" XXXX", " XXXX"]),
    ] {
        let input = format!("{setup}\x1b[{operation}\x1b[6n");
        replay(6, 2, input.as_bytes(), b"\x1b[2;6R", |t| {
            for (row, expected_line) in expected.into_iter().enumerate() {
                let cells = t.row_cells(row);
                let text: String = cells
                    .iter()
                    .filter(|c| !c.is_spacer())
                    .map(|c| c.char().unwrap())
                    .collect();
                assert_eq!(text.trim_end(), expected_line);
                if operation.ends_with('{') && row == 1 {
                    assert!(cells[0].is_wide() && cells[1].is_spacer());
                } else {
                    assert!(!cells[0].is_wide() && !cells[1].is_spacer());
                    let outside_flags = if row == 0 {
                        flags::ITALIC
                    } else {
                        flags::ITALIC | flags::PROTECTED
                    };
                    assert_eq!(
                        (cells[0].flags, cells[0].fg),
                        (outside_flags, Color::indexed(6))
                    );
                    assert_eq!(cells[1].flags & flags::PROTECTED, 0);
                }
                assert!(!cells[4].is_wide() && !cells[5].is_spacer());
                assert_eq!(
                    (cells[5].flags, cells[5].fg),
                    (flags::ITALIC, Color::indexed(6))
                );
                let bg = if operation.ends_with('{') {
                    Color::DEFAULT
                } else {
                    Color::indexed(5)
                };
                assert_eq!(cells[4].bg, bg);
            }
        });
    }
}

#[test]
fn rectangular_copy_preserves_overlapping_sources() {
    let setup = "abcdef\r\nghijkl\r\nmnopqr\r\nstuvwx";
    for (args, expected) in [
        ("1;1;2;4;1;2;2;1", ["abcdef", "gabcdl", "mghijr", "stuvwx"]),
        ("2;2;3;5;1;1;1;1", ["hijkef", "nopqkl", "mnopqr", "stuvwx"]),
        ("1;1;1;4;1;1;2;1", ["aabcdf", "ghijkl", "mnopqr", "stuvwx"]),
        ("1;2;1;5;1;1;1;1", ["bcdeef", "ghijkl", "mnopqr", "stuvwx"]),
    ] {
        let input = format!("{setup}\x1b[{args}$v");
        replay(6, 4, input.as_bytes(), b"", |t| {
            assert_eq!(t.screen_lines(), expected, "{args}");
        });
    }
}

#[test]
fn rectangular_copy_clamps_to_origin_margins() {
    let input = b"abcdef\r\nghijkl\r\nmnopqr\r\nstuvwx\x1b[2;3r\x1b[?69h\x1b[2;5s\
                  \x1b[1;1;1;1;7;4;6;9$v\x1b[?6h\
                  \x1b[1;1;99;99;1;2;3;1$v\x1b[1;4;1;4;1;99;99;1$v\x1b[6n";
    replay(6, 4, input, b"\x1b[1;1R", |t| {
        assert_eq!(t.screen_lines(), ["abcdef", "ghijkl", "mnohkr", "stuvwa"]);
    });
}

#[test]
fn rectangular_copy_handles_defaults_and_invalid_parameters() {
    let input = b"abcdef\r\nghijkl\r\nmnopqr\r\nstuvwx\
                  \x1b[2;2;;;1;0;0$v\x1b[3;1;2;4;1;1;1;1$v\
                  \x1b[1;4;2;3;1;1;1;1$v\x1b[1:2;1;1;1;1;4;5;1$v";
    replay(6, 4, input, b"", |t| {
        assert_eq!(t.screen_lines(), ["hijklf", "nopqrl", "tuvwxr", "stuvwx"]);
    });
}

#[test]
fn rectangular_copy_keeps_cell_attributes_and_pending_wrap() {
    let input = "\x1b[44m\x1b[2;1H\x1b[2K\x1b[1;1H\
                 \x1b[1;32;45;58;5;3m\x1b[1\"qA\u{301}\x1b[0\"q\x1b[mB\
                 \x1b[3;1Huvwxyz\x1b[31;42m\x1b[1;1;2;2;1;3;3;1$v\x1b[6n!";
    replay(6, 4, input.as_bytes(), b"\x1b[3;6R", |t| {
        assert_eq!(t.row_cells(2)[2..4], t.row_cells(0)[..2]);
        let copied = t.row_cells(2)[2];
        assert_eq!(copied.flags, flags::BOLD | flags::PROTECTED);
        assert_eq!(
            (copied.fg, copied.bg),
            (Color::indexed(2), Color::indexed(5))
        );
        assert_eq!(t.cell_extra(&copied).ul, Color::indexed(3));
        let mut cluster = String::new();
        t.cell_text(&copied, &mut cluster);
        assert_eq!(cluster, "A\u{301}");
        assert_eq!(t.row_cells(3)[2..4], t.row_cells(1)[..2]);
        assert_eq!(t.row_cells(3)[2].bg, Color::indexed(4));
        assert_eq!(t.row_cells(3)[0].char(), Some('!'));
        assert_eq!(t.scrollback().len(), 0);
    });
}

#[test]
fn rectangular_copy_preserves_whole_wide_pairs_and_blanks_cut_halves() {
    let input = "A\x1b[36m界\x1b[mBCDEF\r\n\x1b[35m界\x1b[mXY\x1b[35m界\x1b[mZT\
                 \x1b[1;3;1;5;1;2;2;1$v\x1b[1;2;1;3;1;2;4;1$v\x1b[1;2;1;3;1;2;8;1$v";
    replay(8, 2, input.as_bytes(), b"", |t| {
        assert_eq!(t.screen_lines(), ["A界BCDEF", "  B界 Z"]);
        let source = t.row_cells(0);
        let target = t.row_cells(1);
        assert_eq!(target[3..5], source[1..3]);
        for (col, color) in [(0, 5), (1, 6), (5, 5), (7, 6)] {
            assert_eq!(target[col].char(), Some(' '));
            assert_eq!(target[col].flags, 0);
            assert_eq!(target[col].fg, Color::indexed(color));
        }
    });
}

#[test]
fn rectangular_checksum_counts_written_spaces_and_dec_attributes() {
    let input = b"A B\x1b[2;2H\x1b[1;4;5;7;8;31;44m\x1b[1\"qX\
                  \x1b[21;3;1;1;2;7*y\x1b[22;1;1;4;1;7*y\x1b[23;1;1;2;1;2*y\
                  \x1b[24;1;2;2;2;2*y\x1b[25;1;2;2;1;3*y\
                  \x1b[0;45m\x1b[2K\x1b[26;1;2;1;2;7*y\x1b[6n";
    // A + space + B + X + (0x80 + 0x40 + 0x20 + 0x10 + 0x08 + 0x04).
    let replies = b"\x1bP21!~FE09\x1b\\\x1bP22!~0000\x1b\\\x1bP23!~FFE0\x1b\\\
                    \x1bP24!~FEAC\x1b\\\x1bP25!~0000\x1b\\\x1bP26!~0000\x1b\\\x1b[2;3R";
    replay(7, 3, input, replies, |t| {
        assert_eq!(t.screen_lines(), ["A B", "", ""]);
    });
}

#[test]
fn rectangular_checksum_uses_origin_bounds_and_preserves_pending_wrap() {
    let input = b"ABCDEF\r\nGHIJKL\r\nMNOPQR\x1b[2;3r\x1b[?69h\x1b[2;4s\x1b[?6h\
                  \x1b[1;3HZ\x1b[7;1;1;2;99;99*y\x1b[8;1;1;1*y\
                  \x1b[9;1;1:2;1;1;1*y\x1b[6nY\x1b[6n";
    // The first rectangle covers I, Z, O and P. The second also includes H and N.
    let replies = b"\x1bP7!~FEBE\x1b\\\x1bP8!~FE28\x1b\\\x1b[1;3R\x1b[2;2R";
    replay(6, 3, input, replies, |t| {
        assert_eq!(t.screen_lines(), ["ABCDEF", "GHIZKL", "MYOPQR"]);
    });
}

#[test]
fn rectangular_checksum_copies_drawn_blanks_and_uses_the_active_screen() {
    let input = b"A \x1b[1;1;1;2;1;2;2;1$v\x1b[32;2;4;2;4$x\x1b[2;5;2;5$z\
                  \x1b[11;1;2;1;2;6*y\x1b[?1049hZ\x1b[12;1;1;1;2;6*y\
                  \x1b[?1049l\x1b[13;1;1;1;2;6*y\x1b[2;2*y";
    let replies = b"\x1bP11!~FF5F\x1b\\\x1bP12!~FFA6\x1b\\\x1bP13!~FEFE\x1b\\\x1bP2!~FF5F\x1b\\";
    replay(6, 2, input, replies, |t| {
        assert_eq!(t.screen_lines(), ["A", " A"]);
    });
}

#[test]
fn rectangular_checksum_uses_dec_character_codes() {
    let input = "\x1b[?2027h中👩‍💻e\u{301}ÿĀ\x1b[1;1;1;1;1;2*y\x1b[2;1;1;2;1;2*y\
                 \x1b[3;1;1;3;1;4*y\x1b[4;1;1;5;1;5*y\x1b[5;1;1;6;1;6*y\
                 \x1b[6;1;1;7;1;7*y";
    // xterm's default is the negative sum modulo 65536. Each wide pair
    // contributes 0x1b + 0x1b, including its continuation cell.
    // The Latin cluster contributes its base 0x65, ÿ contributes 0xff,
    // and Ā is outside the 8-bit printable range and contributes 0x1b.
    let replies = b"\x1bP1!~FFCA\x1b\\\x1bP2!~FFE5\x1b\\\x1bP3!~FFCA\x1b\\\
                    \x1bP4!~FF9B\x1b\\\x1bP5!~FF01\x1b\\\x1bP6!~FFE5\x1b\\";
    replay(9, 2, input.as_bytes(), replies, |_| {});
}

#[test]
fn rectangular_checksum_distinguishes_rectangle_written_spaces_from_untouched_cells() {
    // DECSACE selects rectangle extent. DECCARA resets rendition in columns
    // 2–3 and DECSERA blanks column 5, leaving columns 1, 4 and 6 untouched.
    let input = b"\x1b[2*x\x1b[1;2;1;3;0$r\x1b[1;5;1;5\x24{\
                  \x1b[1;1;1;1;1;6*y\x1b[2;1;1;4;1;4*y";
    // The three drawn spaces contribute -(3 * 0x20) = 0xffa0.
    // The untouched cell in column 4 contributes zero.
    let replies = b"\x1bP1!~FFA0\x1b\\\x1bP2!~0000\x1b\\";
    replay(6, 2, input, replies, |_| {});
}

#[test]
fn rectangular_checksum_counts_spaces_from_each_print_path() {
    for (label, cols, text, sum) in [
        ("single byte", 5, " ", 0xffe0),
        ("fresh run", 5, "A ", 0xff9f),
        ("overwrite run", 5, "ABC\r  ", 0xff7d),
        ("insert mode", 5, "\x1b[4h ", 0xffe0),
        ("repeat", 5, " \x1b[2b", 0xffa0),
        ("no wrap overflow", 3, "\x1b[?7l AB ", 0xff7f),
    ] {
        let mut t = screen(cols, 2);
        t.advance(text.as_bytes());
        t.advance(b"\x1b[1;1;1;1;1;99*y");
        // Negate 0x20 per written space plus the ASCII code of any remaining
        // letter: A for the fresh run and overflow, C for the overwrite.
        assert_eq!(
            t.take_replies(),
            format!("\x1bP1!~{sum:04X}\x1b\\").as_bytes(),
            "{label}"
        );
    }
}

#[test]
fn checksum_marked_space_keeps_blank_cell_semantics() {
    let mut t = screen(4, 2);
    t.advance(b"A B");
    let space = &t.row_cells(0)[1];
    // The checksum bookkeeping does not change the cell's blank rendition
    // or make it count as visible output.
    assert!(space.is_erased_blank());
    assert!(space.holds_no_output());
    assert!(space.is_plain_blank());
    t.advance(b"\x1b[1;1;1;2;1;2*y");
    // One drawn space contributes -0x20, despite the blank rendition.
    assert_eq!(t.take_replies(), b"\x1bP1!~FFE0\x1b\\");
}

#[test]
fn rectangular_checksum_flood_stops_at_the_work_budget() {
    let mut t = screen(64, 32);
    let request = b"\x1b[1;1*y";
    let flood = request.repeat(32);
    t.advance(&flood);
    // One screen of initial credit plus 32 * 7 * 16 cells buys two
    // 2048-cell scans. The blank screen contributes zero to each reply.
    assert_eq!(t.take_replies(), b"\x1bP1!~0000\x1b\\\x1bP1!~0000\x1b\\");
    t.advance(request);
    assert!(t.take_replies().is_empty());
}

#[test]
fn checksums_are_refused_unless_the_embedder_asks() {
    let requests = [
        "\x1b[1;1;1;1;1;1*y",
        "\x1b[1;1;1;1;5;16*y",
        "\x1b[2;2*y",
        "\x1b[*y",
        "\x1b[7;0;0;0;0;0*y",
    ]
    .concat();
    let mut t = Term::new(Config::default());
    t.advance(b"secret");
    let ask = |t: &mut Term, after: &str| {
        t.advance(requests.as_bytes());
        // The next request is still answered: the refused ones left nothing behind.
        t.advance(b"\x1b[5n");
        assert_eq!(t.take_replies(), b"\x1b[0n", "after {after:?}");
    };
    ask(&mut t, "the start");
    // Nothing a program can write turns them on: resets, xterm's own switch (XTCHECKSUM), any mode.
    for escape in ["\x1b[!p", "\x1bc", "\x1b[0#y", "\x1b[31#y", "\x1b[2*x"] {
        t.advance(escape.as_bytes());
        ask(&mut t, escape);
    }
    for mode in 0..=9999 {
        for escape in [format!("\x1b[{mode}h"), format!("\x1b[?{mode}h")] {
            t.advance(escape.as_bytes());
            ask(&mut t, &escape);
        }
        // Mode 2 off is the VT52, which has no such request.
        if mode != 2 {
            t.advance(format!("\x1b[?{mode}l").as_bytes());
            ask(&mut t, "a reset mode");
        }
    }
}

#[test]
fn rectangular_attributes_change_and_reverse_the_selected_flags() {
    let input = "\x1b[3;31;44;58;5;2m\x1b[1\"qA\u{301}BCDEF\x1b[0\"q\x1b[9m\
                 \x1b[2*x\x1b[1;1;1;6;1;4;5;7;8$r\x1b[1;2;1;2;0$r\
                 \x1b[1;3;1;3;22;24;25;27;28;1;3;9$r\x1b[1;4;1;4;0$t\
                 \x1b[1;5;1;5;1;4;5;7;8;8$t\x1b[1;6;1;6;8$t\x1b[6n!";
    replay(6, 2, input.as_bytes(), b"\x1b[1;6R", |t| {
        assert_eq!(t.screen_lines(), ["A\u{301}BCDEF", "!"]);
        let classic = flags::BOLD | (1 << flags::UL_SHIFT) | flags::BLINK | flags::INVERSE;
        for (cell, style) in t.row_cells(0).iter().zip([
            classic | flags::INVISIBLE,
            flags::INVISIBLE,
            flags::BOLD,
            flags::INVISIBLE,
            flags::INVISIBLE,
            classic,
        ]) {
            assert_eq!(cell.flags, style | flags::ITALIC | flags::PROTECTED);
            assert_eq!((cell.fg, cell.bg), (Color::indexed(1), Color::indexed(4)));
            assert_eq!(t.cell_extra(cell).ul, Color::indexed(2));
        }
        assert_eq!(t.row_cells(1)[0].flags, flags::ITALIC | flags::STRIKE);
        assert!(t.row(0).wrapped());
    });
}

#[test]
fn rectangular_attributes_use_stream_or_exact_extent() {
    // The endpoints are relative to both origin margins. The stream wraps at the physical edges.
    let setup = "ab\x1b[1;4Hdef\r\nghijkl\r\nmnopqr\x1b[?69h\x1b[2;5s\x1b[?6h";
    for (select, expected) in [
        ("", ["...BBB", "BBBBBB", "BBBB.."]),
        ("\x1b[2*x", ["..BB..", "..BB..", "..BB.."]),
        ("\x1b[2*x\x1b[*x", ["...BBB", "BBBBBB", "BBBB.."]),
        ("\x1b[2*x\x1b[1*x", ["...BBB", "BBBBBB", "BBBB.."]),
    ] {
        let input = format!("{setup}{select}\x1b[1;2;99;3;1$r\x1b[6n");
        replay(6, 3, input.as_bytes(), b"\x1b[1;1R", |t| {
            assert_eq!(t.screen_lines(), ["ab def", "ghijkl", "mnopqr"]);
            for (row, expected) in expected.into_iter().enumerate() {
                for (cell, marker) in t.row_cells(row).iter().zip(expected.bytes()) {
                    assert_eq!(cell.flags, if marker == b'B' { flags::BOLD } else { 0 });
                }
            }
        });
    }
}

#[test]
fn rectangular_attributes_keep_wide_cells_and_reset_extent_on_ris() {
    let input = "\x1b[2*x\x1bP$q*x\x1b\\\x1bc\x1bP$q*x\x1b\\界AB\r\nCDEF\
                 \x1b[1;2;2;3;5$t\x1b[2;4;1;4;7$r\x1b[1;4;2;3;7$r\x1b[1;1;1;2;1:4$r";
    replay(
        4,
        2,
        input.as_bytes(),
        b"\x1bP1$r2*x\x1b\\\x1bP1$r0*x\x1b\\",
        |t| {
            assert_eq!(t.screen_lines(), ["界AB", "CDEF"]);
            let first = t.row_cells(0);
            assert_eq!(first[0].flags, flags::WIDE);
            assert_eq!(first[1].flags, flags::SPACER | flags::BLINK);
            assert_eq!(first[2].flags, flags::BLINK);
            assert_eq!(first[3].flags, flags::BLINK);
            let second: Vec<_> = t.row_cells(1).iter().map(|c| c.flags).collect();
            assert_eq!(second, [flags::BLINK, flags::BLINK, flags::BLINK, 0]);
        },
    );
}

#[test]
fn index_and_reverse_index_move_only_the_region() {
    for (motion, rows, pos, blank, moved) in [
        ("4;1H\x1bD", ["A", "C", "D", "", "E"], "4;1", 3, 1),
        ("2;1H\x1bM", ["A", "", "B", "C", "E"], "2;1", 1, 3),
    ] {
        let input =
            format!("A\r\nB\r\n\x1b[3;32mC\x1b[m\r\nD\r\nE\x1b[2;4r\x1b[1;45m\x1b[{motion}\x1b[6n");
        replay(
            6,
            5,
            input.as_bytes(),
            format!("\x1b[{pos}R").as_bytes(),
            |t| {
                assert_eq!(t.screen_lines(), rows);
                assert_eq!(t.scrollback().len(), 0);
                let c = t.row_cells(moved)[0];
                assert_eq!((c.flags, c.fg), (flags::ITALIC, Color::indexed(2)));
                for cell in t.row_cells(blank) {
                    assert_eq!((cell.bg, cell.flags), (Color::indexed(5), 0));
                }
            },
        );
    }
}

#[test]
fn saved_graphics_shift_and_pen_survive_ascii_output() {
    for (code, graphics) in [('q', '─'), ('x', '│'), ('l', '┌')] {
        let input = format!(
            "\x1b)0\x0e\x1b[4;33m\x1b7\x0f\x1b)B\x1b[m\x1b[2H{code}\x1b8{code}\x0f{code}\x1b[6n"
        );
        replay(8, 3, input.as_bytes(), b"\x1b[1;3R", |t| {
            let row = t.row_cells(0);
            assert_eq!((row[0].ch, row[1].ch), (graphics as u32, code as u32));
            assert_eq!(row[0].fg, Color::indexed(3));
            assert_eq!(row[0].flags, 1 << flags::UL_SHIFT);
            assert_eq!(t.row_cells(1)[0].ch, code as u32);
            assert_eq!(t.row_cells(1)[0].flags, 0);
        });
    }
}

#[test]
fn nrcs_maps_all_replacements_and_xterm_aliases() {
    let positions = "#@[\\]^_`{|}~";
    for (designators, expected) in [
        ("A", "£@[\\]^_`{|}~"),
        ("4", "£¾ĳ½|^_`¨ƒ¼´"),
        ("C5", "#@ÄÖÅÜ_éäöåü"),
        ("Rf", "£à°ç§^_`éùè¨"),
        ("Q9", "#àâçêî_ôéùèû"),
        ("K", "#§ÄÖÜ^_`äöüß"),
        ("Y", "£§°çé^_ùàòèì"),
        ("E6`", "#ÄÆØÅÜ_äæøåü"),
        ("Z", "£§¡Ñ¿^_`°ñç~"),
        ("H7", "#ÉÄÖÅÜ_éäöåü"),
        ("=", "ùàéçêîèôäöüû"),
    ] {
        for final_byte in designators.chars() {
            for (slot, invoke) in [('(', ""), (')', "\x0e"), ('*', "\x1bn"), ('+', "\x1bo")] {
                let input = format!(
                    "\x1b[?42h\x1b{slot}{final_byte}{invoke}a{positions}é界\r\n\
                     \x1b[?2027h\x1b[?42l{positions}\r\n\x1b[?42h{positions}"
                );
                replay(20, 3, input.as_bytes(), b"", |t| {
                    assert_eq!(
                        t.screen_lines(),
                        [format!("a{expected}é界"), positions.into(), expected.into()],
                        "ESC {slot} {final_byte}"
                    );
                });
            }
        }
    }
}

#[test]
fn nrcs_single_shifts_and_saved_designations() {
    let input = b"\x1b[?42h\x1b(A\x1b)K\x1b*Y\x1b+=\
                  \x1bN@@\x1bO##\x0e@@\x1bn\x1b7\x1b*B\x1bo@@\x1b8@@\x0f##";
    replay(16, 2, input, b"", |t| {
        assert_eq!(t.screen_lines()[0], "§@ù£§§§§££");
    });
    let input = b"\x1b[?42h\x1b*Y\x1b+=\x1bN\r\x1bO##\x1bN@@\
                  \x1b)0\x1b[?42l\x0eqq\x0f\x1bN@@";
    replay(16, 2, input, b"", |t| {
        assert_eq!(t.screen_lines()[0], "ù#§@──@@");
    });
}

#[test]
fn nrcs_reports_mode_and_resets_character_sets() {
    let input = b"\x1b[?42$p\x1b(A##\x1b[?42h\x1b[?42$p\x1b+=\x1bo##\
                  \x1bN\x1b[!p\x1b[?42$p\x1bo##\x1b[?42l\x1b[?42$p";
    replay(
        12,
        2,
        input,
        b"\x1b[?42;2$y\x1b[?42;1$y\x1b[?42;1$y\x1b[?42;2$y",
        |t| assert_eq!(t.screen_lines()[0], "##ùù##"),
    );
    let input = b"\x1b[?42h\x1b*Y\x1bn@@\x1bO\x1bc\x1b[?42$p\x1b[?42h\x1bn@@";
    replay(12, 2, input, b"\x1b[?42;2$y", |t| {
        assert_eq!(t.screen_lines()[0], "@@");
    });
}

#[test]
fn nrcs_applies_to_rectangle_fill_and_repeats_the_rendered_character() {
    let input = b"\x1b[?42h\x1b(4\x1b[93;2;1;2;3$x\x1b[4h]\x1b[2b";
    replay(8, 2, input, b"", |t| {
        assert_eq!(t.screen_lines(), ["|||", "|||"]);
    });
}

#[test]
fn rendition_query_matches_written_cells_and_selective_resets() {
    for (style, index, rgb) in [(2, 42, [9, 17, 255]), (5, 173, [101, 0, 26])] {
        let [r, g, b] = rgb;
        let input = format!(
            "\x1b[1;2;7;4:{style};38:2::{r}:{g}:{b};48;5;{index};58;5;6mA\x1bP$qm\x1b\\\
             \x1b[22;24;39;59mB\x1bP$qm\x1b\\\x1b[mC\x1bP$qm\x1b\\"
        );
        let replies = format!(
            "\x1bP1$r0;1;2;7;4:{style};38;2;{r};{g};{b};48;5;{index};58;5;6m\x1b\\\
             \x1bP1$r0;7;48;5;{index}m\x1b\\\x1bP1$r0m\x1b\\"
        );
        replay(8, 3, input.as_bytes(), replies.as_bytes(), |t| {
            let row = t.row_cells(0);
            let (a, b_cell, c) = (&row[0], &row[1], &row[2]);
            assert_eq!(
                a.flags,
                flags::BOLD | flags::FAINT | flags::INVERSE | (style << flags::UL_SHIFT)
            );
            assert_eq!(
                (a.fg, a.bg, t.cell_extra(a).ul),
                (
                    Color::rgb(r, g, b),
                    Color::indexed(index),
                    Color::indexed(6)
                )
            );
            assert_eq!(b_cell.flags, flags::INVERSE);
            assert_eq!(
                (b_cell.fg, b_cell.bg, t.cell_extra(b_cell).ul),
                (Color::DEFAULT, Color::indexed(index), Color::DEFAULT)
            );
            assert_eq!((c.flags, c.fg, c.bg), (0, Color::DEFAULT, Color::DEFAULT));
        });
    }
}

#[test]
fn private_erase_uses_the_same_background_as_ordinary_erase() {
    for prefix in ["", "?"] {
        for (op, expected) in [("K", ["ab", "efgh"]), ("J", ["ab", ""])] {
            let input =
                format!("\x1b[1;31;44mabcd\r\nefgh\x1b[1;3H\x1b[7;46m\x1b[{prefix}{op}\x1b[6n");
            replay(6, 2, input.as_bytes(), b"\x1b[1;3R", |t| {
                assert_eq!(t.screen_lines(), expected);
                assert_eq!(t.row_cells(0)[1].flags, flags::BOLD);
                for (i, line) in expected.iter().enumerate() {
                    for cell in &t.row_cells(i)[line.len()..] {
                        if i == 0 || op == "J" {
                            assert_eq!(
                                (cell.flags, cell.fg, cell.bg),
                                (0, Color::DEFAULT, Color::indexed(6))
                            );
                        }
                    }
                }
            });
        }
    }
}

#[test]
fn cursor_keys_follow_decckm_through_ignored_negotiation() {
    let mut t = screen(12, 4);
    for (action, status, intro) in [('h', 1, 'O'), ('l', 2, '[')] {
        t.advance(format!("\x1b[?1{action}\x1b[>4;2m\x1b[>3u\x1b[?u\x1b[?1$p\x1b[c").as_bytes());
        assert_eq!(
            t.take_replies(),
            // kitty flags 1 and 2 are kept; presses leave unmodified arrows as DECCKM says
            format!("\x1b[?3u\x1b[?1;{status}$y\x1b[?62;22c").as_bytes()
        );
        for (key, end) in [(Named::Up, 'A'), (Named::Left, 'D')] {
            let event = KeyInput::plain(Key::Named(key));
            assert_eq!(
                encode_key(&event, &t.input_modes()).unwrap(),
                format!("\x1b{intro}{end}").as_bytes()
            );
        }
    }
}

#[test]
fn device_and_geometry_replies_stay_ordered_around_silent_queries() {
    for (cols, rows, w, h) in [(13, 7, 8, 16), (41, 9, 11, 23)] {
        let mut t = screen(cols, rows);
        t.set_cell_pixels(w, h);
        t.advance(b"\x05\x1b[5n\x1b[1c\x1b[>0c\x1b[14t\x1b[21t\x1b[16t\x1b[18t\x1bP$qz\x1b\\");
        let reply = format!(
            "\x1b[0n\x1b[>1;277;0c\x1b[4;{};{}t\x1b[6;{h};{w}t\x1b[8;{rows};{cols}t\x1bP0$r\x1b\\",
            rows * h as usize,
            cols * w as usize
        );
        assert_eq!(t.take_replies(), reply.as_bytes());
    }
}

#[test]
fn double_lines_halve_the_columns_and_keep_the_pen() {
    // ESC # 3, 4 and 6 on an 8-column screen: the row holds 4 columns, the cursor clamps to its half and wraps there
    for (request, size) in [
        ("\x1b#3", LineSize::DoubleTop),
        ("\x1b#4", LineSize::DoubleBottom),
        ("\x1b#6", LineSize::DoubleWidth),
    ] {
        let input = format!("\x1b[2;4H\x1b[3mA{request}BC\x1b[6n\x1b[2;8H\x1b[6n\x1b[?2$p");
        replay(
            8,
            3,
            input.as_bytes(),
            b"\x1b[3;2R\x1b[2;4R\x1b[?2;1$y",
            |t| {
                // the row wrapped at its half: it is shown to the screen's width
                assert_eq!(t.screen_lines(), ["", "   B    ", "C"]);
                assert!(t.row(1).wrapped());
                assert_eq!(t.line_size(1), size);
                assert_eq!(t.line_size(2), LineSize::Single);
                assert_eq!(t.row_cells(1)[3].flags, flags::ITALIC);
            },
        );
    }
}

#[test]
fn single_width_restores_and_keeps_the_hidden_cells() {
    // cells past the half stay while the row is double, and show again after ESC # 5
    let input = b"abcdefgh\x1b[1;1H\x1b#6\x1b[9C\x1b[6n\x1b#5\x1b[9C\x1b[6n";
    replay(8, 2, input, b"\x1b[1;4R\x1b[1;8R", |t| {
        assert_eq!(t.line_size(0), LineSize::Single);
        assert_eq!(t.screen_lines()[0], "abcdefgh");
    });
}

#[test]
fn line_sizes_follow_scrolling_and_line_edits() {
    // the attribute moves with its row through IL, DL and a scroll, and erased rows come in single
    let input = b"\x1b[2;1H\x1b#6X\x1b[1;1H\x1b[L\x1b[6n";
    replay(8, 4, input, b"\x1b[1;1R", |t| {
        let sizes: Vec<_> = (0..4).map(|r| t.line_size(r)).collect();
        assert_eq!(sizes[2], LineSize::DoubleWidth);
        assert_eq!(sizes.iter().filter(|s| s.is_double()).count(), 1);
    });
    let input = b"\x1b[3;1H\x1b#3\x1b[1;1H\x1b[M\x1b[4;1H\n";
    replay(8, 4, input, b"", |t| {
        let sizes: Vec<_> = (0..4).map(|r| t.line_size(r)).collect();
        assert_eq!(
            sizes,
            [
                LineSize::DoubleTop,
                LineSize::Single,
                LineSize::Single,
                LineSize::Single
            ]
        );
    });
    // EL 2 and ED 2 restore single width
    let input = b"\x1b#6\x1b[2K\x1b[2;1H\x1b#4\x1b[2J";
    replay(8, 3, input, b"", |t| {
        assert!((0..3).all(|r| t.line_size(r) == LineSize::Single));
    });
}

#[test]
fn line_sizes_survive_resize_unwrapped() {
    // a double row is a line of its own through a reflow: kept whole, its size kept, the cursor in its half
    let mut t = screen(8, 3);
    t.advance(b"abcdefgh\x1b[2;1H\x1b#6wxyz\x1b[2;4H");
    let double = |t: &Term| (0..3).find(|&r| t.line_size(r).is_double()).unwrap();
    for (cols, col) in [(6, 2), (4, 1), (8, 1)] {
        t.resize(cols, 3);
        let row = double(&t);
        assert_eq!(t.line_size(row), LineSize::DoubleWidth, "{cols}");
        assert_eq!(t.cursor().row, row);
        assert_eq!(t.cursor().col, col, "{cols}");
        let kept: String = t.row(row).cells[..4]
            .iter()
            .filter_map(|c| c.char())
            .collect();
        assert_eq!(kept, "wxyz", "{cols}");
    }
}

#[test]
fn line_sizes_keep_through_the_scrollback() {
    // a DECDWL row scrolled into the scrollback keeps its size, a reflow there leaves it whole, and it comes back
    // onto the screen intact
    let mut t = screen(8, 2);
    t.advance(b"\x1b#6wxyz\r\n\x1b#4pq\r\nab\r\ncd");
    assert_eq!(t.scrollback().len(), 2);
    assert_eq!(t.history_line_size(0), LineSize::DoubleWidth);
    assert_eq!(t.history_line_size(1), LineSize::DoubleBottom);
    let first = t.first_line();
    assert_eq!(t.line_size_at(first), LineSize::DoubleWidth);
    assert_eq!(t.line_size_at(first + 2), LineSize::Single);
    // a point on the double row maps to the column under it at half the columns
    assert_eq!(t.view_point(first, 5).unwrap().col, 2);
    assert_eq!(t.view_point(first + 2, 5).unwrap().col, 5);
    t.resize(3, 2);
    assert_eq!(t.history_line_size(0), LineSize::DoubleWidth);
    assert_eq!(t.history_line_size(1), LineSize::DoubleBottom);
    t.resize(8, 4);
    assert_eq!(t.line_size(0), LineSize::DoubleWidth);
    assert_eq!(t.line_size(1), LineSize::DoubleBottom);
    assert_eq!(t.line_size(2), LineSize::Single);
    assert_eq!(t.screen_lines()[..3], ["wxyz", "pq", "ab"]);
}

#[test]
fn alignment_resets_line_sizes() {
    let input = b"\x1b#6\x1b[2;1H\x1b#3\x1b#8\x1b[1;8H\x1b[6n";
    replay(8, 2, input, b"\x1b[1;8R", |t| {
        assert!((0..2).all(|r| t.line_size(r) == LineSize::Single));
        assert_eq!(t.screen_lines(), ["EEEEEEEE", "EEEEEEEE"]);
    });
}

#[test]
fn soft_and_full_reset_differ_on_display_but_preserve_history() {
    for (reset, pos, rows, row, col) in [
        ("\x1b[!p", "2;4", ["B", "C XY", "D"], 1, 3),
        ("\x1bc", "1;1", ["Y", "", ""], 0, 0),
    ] {
        let input = format!(
            "A\r\nB\r\nC\r\nD\x1b[2;3r\x1b[?6h\x1b[1;3H\x1b[1;31mX{reset}\x1b[6n\x1bP$qr\x1b\\Y"
        );
        let replies = format!("\x1b[{pos}R\x1bP1$r1;3r\x1b\\");
        replay(8, 3, input.as_bytes(), replies.as_bytes(), |t| {
            assert_eq!(t.screen_lines(), rows);
            assert_eq!(t.scrollback().len(), 1);
            let y = t.row_cells(row)[col];
            assert_eq!((y.flags, y.fg), (0, Color::DEFAULT));
            if row == 1 {
                assert_eq!(t.row_cells(1)[2].flags, flags::BOLD);
            }
        });
    }
}

#[test]
fn alternate_screen_restores_primary_position_and_style() {
    for (col, color) in [(2, 1), (5, 4)] {
        let input = format!(
            "\x1b[2;{col}H\x1b[3;3{color}mP\x1b[?1049h\x1b[H\x1b[0;7mALT\x1b[?1049$p\
             \x1b[?1049l\x1b[?1049$p\x1b[6nQ"
        );
        let replies = format!("\x1b[?1049;1$y\x1b[?1049;2$y\x1b[2;{}R", col + 1);
        replay(9, 3, input.as_bytes(), replies.as_bytes(), |t| {
            assert!(t.screen_lines()[0].is_empty());
            for (cell, ch) in t.row_cells(1)[col - 1..=col].iter().zip(['P', 'Q']) {
                assert_eq!(
                    (cell.ch, cell.flags, cell.fg),
                    (ch as u32, flags::ITALIC, Color::indexed(color))
                );
            }
        });
    }
}

#[test]
fn selective_erase_keeps_protected_cells_and_ordinary_erase_does_not() {
    // "ab" unprotected, "CD" protected by DECSCA (kept over SGR 0), "e" unprotected after DECSCA 0; row 2 by SPA/EPA
    let setup = "\x1b[1\"q\x1b[m\x1b[0\"qab\x1b[1\"q\x1b[0mCD\x1b[2\"qe\r\n\x1bVXY\x1bWz";
    for (op, expected) in [
        ("?K", ["  CD", "XYz"]),
        ("?2K", ["  CD", "XYz"]),
        ("?J", ["  CD", "XY"]),
        ("?2J", ["  CD", "XY"]),
        ("K", ["", "XYz"]),
        ("2J", ["", ""]),
    ] {
        let input = format!("{setup}\x1b[1;1H\x1b[{op}\x1bP$q\"q\x1b\\");
        replay(6, 2, input.as_bytes(), b"\x1bP1$r0\"q\x1b\\", |t| {
            assert_eq!(t.screen_lines(), expected, "{op}");
        });
    }
}

#[test]
fn protection_follows_decsc_decrc_and_is_cleared_by_decstr_and_ris() {
    for (tail, reply) in [
        ("\x1b7\x1b[0\"q\x1b8", "1"),
        ("\x1b[!p", "0"),
        ("\x1bc", "0"),
        ("\x1bW", "0"),
    ] {
        let input = format!("\x1b[1\"q{tail}\x1bP$q\"q\x1b\\");
        let reply = format!("\x1bP1$r{reply}\"q\x1b\\");
        replay(4, 2, input.as_bytes(), reply.as_bytes(), |t| {
            let _ = t;
        });
    }
    // a protected wide character survives DECSEL whole; an unprotected one goes whole
    replay(
        6,
        1,
        "\x1b[1\"q中\x1b[0\"q文\x1b[?2K".as_bytes(),
        b"",
        |t| {
            assert_eq!(t.screen_lines(), ["中"]);
            assert!(t.row_cells(0)[1].is_spacer());
            assert!(!t.row_cells(0)[3].is_spacer());
        },
    );
}

#[test]
fn vt52_mode_entered_and_left() {
    // DECANM reset: CSI is no longer parsed (`[6n` prints), ESC Z identifies, ESC Y places (clamped), ESC < returns.
    let input = "AB\x1b[?2l\x1b[6n\x1bZ\x1bY\x22\x23X\x1bY\x7f\x7fZ\x1b<\x1b[6n\x1b[?2$p";
    replay(8, 4, input.as_bytes(), b"\x1b/Z\x1b[4;8R\x1b[?2;1$y", |t| {
        assert_eq!(t.screen_lines(), ["AB6n", "", "   X", "       Z"]);
        assert!(!t.modes().vt52);
    });
}

#[test]
fn vt52_moves_stop_at_edges_and_edit() {
    // A at the top and D at the left do not scroll or wrap; I at the top scrolls down; J and K erase; H homes.
    let input = "\x1b[?2l\x1bA\x1bDa\x1bI\x1bH\x1bB\x1bB\x1bB\x1bB\x1bC\x1bCbcd\x1bD\x1bD\x1bK\x1bF`q\x1bGq\x1b=";
    replay(6, 3, input.as_bytes(), b"", |t| {
        assert_eq!(t.screen_lines(), ["", "a", "  b\u{25c6}\u{2500}q"]);
        assert!(t.modes().vt52 && t.modes().app_keypad);
    });
    let input = "1\r\n2\r\n3\x1b[?2l\x1bH\x1bB\x1bJ";
    replay(4, 3, input.as_bytes(), b"", |t| {
        assert_eq!(t.screen_lines(), ["1", "", ""]);
    });
}

#[test]
fn vt52_cursor_keys() {
    let mut t = screen(8, 3);
    t.advance(b"\x1b[?1h\x1b[?2l");
    let up = KeyInput::plain(Key::Named(Named::Up));
    assert_eq!(encode_key(&up, &t.input_modes()).unwrap(), b"\x1bA");
    t.advance(b"\x1b<");
    assert_eq!(encode_key(&up, &t.input_modes()).unwrap(), b"\x1bOA");
}

#[test]
fn vt52_keypad() {
    let mut t = screen(8, 3);
    t.advance(b"\x1b[?2l\x1b=");
    let kp = |p| KeyInput {
        numlock: true,
        ..KeyInput::plain(Key::Keypad(p))
    };
    let m = t.input_modes();
    assert_eq!(encode_key(&kp(Keypad::Digit(0)), &m).unwrap(), b"\x1b?p");
    assert_eq!(encode_key(&kp(Keypad::Digit(9)), &m).unwrap(), b"\x1b?y");
    assert_eq!(encode_key(&kp(Keypad::Decimal), &m).unwrap(), b"\x1b?n");
    assert_eq!(encode_key(&kp(Keypad::Minus), &m).unwrap(), b"\x1b?m");
    assert_eq!(encode_key(&kp(Keypad::Enter), &m).unwrap(), b"\x1b?M");
    let pf2 = KeyInput::plain(Key::Named(Named::F(2)));
    assert_eq!(encode_key(&pf2, &m).unwrap(), b"\x1bQ");
    t.advance(b"\x1b>");
    let m = t.input_modes();
    assert_eq!(encode_key(&kp(Keypad::Digit(7)), &m).unwrap(), b"7");
    assert_eq!(encode_key(&kp(Keypad::Enter), &m).unwrap(), b"\r");
    assert_eq!(encode_key(&pf2, &m).unwrap(), b"\x1bQ");
    t.advance(b"\x1b<");
    assert_eq!(encode_key(&pf2, &t.input_modes()).unwrap(), b"\x1bOQ");
}

const RECT: &[u8] = b"AAAAAAAA\r\nBBBBBBBB\r\nCCCCCCCC\r\nDDDDDDDD\x1b[?69h\x1b[3;5s";

#[test]
fn left_right_margins_confine_printing_and_scrolling() {
    // DECSLRM homes; printing inside the margins wraps at the right one onto the left one
    let input = b"\x1b[?69h\x1b[3;5s\x1b[6n\x1b[1;3Habcdef\x1b[6n\x1b[?69$p\x1bP$qs\x1b\\";
    let replies = b"\x1b[1;1R\x1b[2;5R\x1b[?69;1$y\x1bP1$r3;5s\x1b\\";
    replay(8, 4, input, replies, |t| {
        assert_eq!(t.screen_lines(), ["  abc   ", "  def", "", ""]);
        assert!(t.row(0).wrapped());
    });
    // IND, RI, SU, SD, IL, DL, ICH and DCH move only the rectangle
    for (op, rows) in [
        (
            "4;3H\x1bD",
            ["AABBBAAA", "BBCCCBBB", "CCDDDCCC", "DD   DDD"],
        ),
        ("4;3H\n", ["AABBBAAA", "BBCCCBBB", "CCDDDCCC", "DD   DDD"]),
        (
            "1;3H\x1bM",
            ["AA   AAA", "BBAAABBB", "CCBBBCCC", "DDCCCDDD"],
        ),
        (
            "1;1H\x1b[S",
            ["AABBBAAA", "BBCCCBBB", "CCDDDCCC", "DD   DDD"],
        ),
        (
            "1;1H\x1b[T",
            ["AA   AAA", "BBAAABBB", "CCBBBCCC", "DDCCCDDD"],
        ),
        (
            "2;4H\x1b[L",
            ["AAAAAAAA", "BB   BBB", "CCBBBCCC", "DDCCCDDD"],
        ),
        (
            "2;4H\x1b[M",
            ["AAAAAAAA", "BBCCCBBB", "CCDDDCCC", "DD   DDD"],
        ),
        (
            "1;4H\x1b[@",
            ["AAA AAAA", "BBBBBBBB", "CCCCCCCC", "DDDDDDDD"],
        ),
        (
            "1;3H\x1b[P",
            ["AAAA AAA", "BBBBBBBB", "CCCCCCCC", "DDDDDDDD"],
        ),
        // outside the margins IND at the bottom does not scroll, ICH does nothing
        (
            "4;7H\x1bD\x1b[@",
            ["AAAAAAAA", "BBBBBBBB", "CCCCCCCC", "DDDDDDDD"],
        ),
    ] {
        let input = [RECT, format!("\x1b[{op}").as_bytes()].concat();
        replay(8, 4, &input, b"", |t| {
            assert_eq!(t.screen_lines(), rows, "{op:?}");
            assert_eq!(t.scrollback().len(), 0, "{op:?}");
        });
    }
    // CR goes to the left margin; DECOM makes CUP and CPR relative to both margins
    let input = [
        RECT,
        b"\x1b[2;8H\rx\x1b[?6h\x1b[1;9HY\x1b[6n\x1b[1;1HX\x1b[6n".as_slice(),
    ]
    .concat();
    replay(8, 4, &input, b"\x1b[1;3R\x1b[1;2R", |t| {
        assert_eq!(t.screen_lines()[0], "AAXAYAAA");
        assert_eq!(t.screen_lines()[1], "BBxBBBBB");
    });
    // resetting DECLRMM clears the margins, after which CSI s saves the cursor again;
    // DECSTR and RIS reset them too
    for (reset, mode) in [("\x1b[?69l", 2), ("\x1b[!p", 1), ("\x1bc", 2)] {
        let input = format!("\x1b[?69h\x1b[3;5s{reset}\x1bP$qs\x1b\\\x1b[?69$p");
        let reply = format!("\x1bP1$r1;8s\x1b\\\x1b[?69;{mode}$y");
        replay(8, 4, input.as_bytes(), reply.as_bytes(), |_| {});
    }
    let mut t = screen(8, 4);
    t.advance(b"\x1b[?69h\x1b[3;5s\x1b[?69l\x1b[3;1H\x1b[s\x1b[H\x1b[uZ");
    assert_eq!(t.screen_lines()[2], "Z");
}
