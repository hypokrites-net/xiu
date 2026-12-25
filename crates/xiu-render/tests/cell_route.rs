use std::{fs, path::Path};

const PAINT: &str = include_str!("../src/paint.rs");

#[test]
fn the_painter_lays_views_then_draws_terms() {
    let paint = PAINT.split_once("pub fn paint<'a>(").unwrap().1;
    let paint = paint.split_once("pub fn paint_term(").unwrap().0;
    let view = paint.split_once("PaintInput::View(view) =>").unwrap().1;
    let (view, term) = view.split_once("PaintInput::Term(term, look) =>").unwrap();
    let after_lay = view.split_once("adapter.lay(view, cols, rows)").unwrap().1;
    assert!(after_lay.contains("self.paint_term("));
    assert!(after_lay.contains("adapter.term()"));
    assert!(term.contains("self.paint_term("));
}

#[test]
fn only_the_adapter_reads_shell_rows_to_lay_out_text() {
    fn check(dir: &Path) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                check(&path);
            } else if path.extension().is_some_and(|ext| ext == "rs") {
                let source = fs::read_to_string(&path).unwrap().replace("\r\n", "\n");
                let production = source.split("#[cfg(test)]\nmod tests").next().unwrap();
                if path.file_name().unwrap() == "view_term.rs" {
                    assert!(
                        !production.contains("Quad {") && !production.contains("CellInstance {")
                    );
                } else {
                    assert!(
                        !production.contains("row.text") && !production.contains("view.rows"),
                        "shell row layout in {}",
                        path.display()
                    );
                }
            }
        }
    }
    check(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src"));
}

#[test]
fn shell_pass_draws_background_then_text_then_decorations_and_cursor() {
    let submit = PAINT.split_once("fn submit_frame(").unwrap().1;
    let rows = submit.split_once("for r in repaint.rows(rows)").unwrap().1;
    let mut pass = rows.split_once("self.panel.draw(").unwrap().0;
    for call in [
        "self.back.draw_row(",
        "self.text.draw_row(",
        "self.front.draw_row(",
    ] {
        pass = pass.split_once(call).expect(call).1;
    }
}
