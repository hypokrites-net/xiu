//! Full-screen recovery sequences. The longer PTY replay lives in xiu-app's tab I/O tests.

use xiu_term::{Config, Term, cell::Color};

#[test]
fn soft_reset_inside_the_alternate_screen_keeps_the_primary_return_position() {
    for bytewise in [false, true] {
        let mut term = Term::new(Config {
            cols: 20,
            rows: 4,
            ..Config::default()
        });
        feed(
            &mut term,
            b"old\r\nA\r\nB\r\nC\r\nzeta> \x1b[3;32m",
            bytewise,
        );
        let primary = term.screen_lines();
        let history = term.scrollback_lines();
        let cursor = *term.cursor();
        assert_eq!(history, ["old"]);

        feed(
            &mut term,
            b"\x1b[?1049h\x1b[Hmonitor\x1b[?25l\x1b=\x1b[31m",
            bytewise,
        );
        let alternate = term.screen_lines();
        feed(&mut term, b"\x1b[!p", bytewise);
        assert_eq!(term.screen_lines(), alternate);
        assert_eq!((term.cursor().row, term.cursor().col), (0, 7));
        assert_eq!(term.cursor().pen.fg, Color::DEFAULT);
        assert!(term.modes().cursor_visible && !term.modes().app_keypad);

        feed(&mut term, b"\x1b[?1049l", bytewise);
        assert!(!term.alt_screen());
        assert_eq!(term.screen_lines(), primary);
        assert_eq!(term.scrollback_lines(), history);
        assert_eq!(*term.cursor(), cursor);
    }
}

fn feed(term: &mut Term, bytes: &[u8], bytewise: bool) {
    for chunk in bytes.chunks(if bytewise { 1 } else { bytes.len() }) {
        term.advance(chunk);
    }
}
