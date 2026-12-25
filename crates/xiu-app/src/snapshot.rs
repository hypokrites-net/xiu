//! `liminal-xiu --snapshot FILE.png`: the shell drawn off-screen with the window's own renderer
//! and painter, each `--type` typed and Enter pressed after it, the animation behind it as it is
//! `--time` seconds in (unless `--no-animation`, or a typed `mystify off`), the overlay's circle in
//! the upper-left corner, written as a PNG. By default the snapshot hides the shell's text (the grey
//! circle, the backdrop alone, nothing typed reaching the shell) unless `--overlay` shows it (the
//! red circle) before anything is typed; a typed `overlay off` hides it again. The window's
//! controls, the triangle, the square and the X, are drawn as in the window: `--maximised` draws
//! it maximised (the square's restore mark) and `--hover` the mouse over a symbol, through the same
//! pointer the window has. No window is opened, nothing is kept (the
//! window's place is not read or written), and nothing is shown but a line on the terminal.

use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::Path;

use xiu_core::backend::{BACKEND_ENV, attempt_order};
use xiu_core::cli::{Snapshot, SnapshotControls};
use xiu_core::controls::{Chrome, DoubleClick, Layout, Pointer};
use xiu_core::shell::{Effect, Key, Shell, ShellInfo};
use xiu_render::fonts::system_glyphs;
use xiu_render::snapshot::{Bench, Picture, snapshot};

use crate::account;
use crate::console::{complain, say};

/// The exit code when the PNG could not be written.
pub const EXIT_NOT_WRITTEN: i32 = 1;

/// The shell with each line of `typed` typed and entered, at a grid of `grid`, its animation on
/// or off as `animation` says until a typed `mystify` changes it; its text shown first when
/// `overlay` (as a click on the circle does), else hidden, so nothing typed
/// reaches it.
pub fn typed_shell(
    info: ShellInfo,
    typed: &[String],
    grid: (usize, usize),
    animation: bool,
    overlay: bool,
) -> Shell {
    let mut shell = Shell::new(info);
    shell.set_animation(animation);
    // the schemes compiled in, as the window has them: a typed `scheme set` chooses among them
    let schemes = crate::schemes::registry();
    shell.set_schemes(&schemes.names(), schemes.default_name());
    shell.set_overlay(overlay);
    shell.resize(grid.0, grid.1);
    for line in typed {
        shell.key(Key::Text(line.clone()));
        if shell.key(Key::Enter) == Effect::Exit {
            // `exit` in a snapshot draws the line as entered; there is no window to close
            break;
        }
    }
    shell
}

/// What a snapshot of `size` at `scale` draws over the scheme: the red circle as the shell's text
/// is `overlay` shown or not, and the triangle, the square and the X with the window maximised or
/// not and the mouse over a symbol or nowhere; the window's own pointer says how each looks.
pub fn snapshot_chrome(
    overlay: bool,
    c: &SnapshotControls,
    size: (u32, u32),
    scale: f64,
) -> Chrome {
    let layout = Layout {
        size,
        scale,
        restore: c.maximised,
    };
    let mut pointer = Pointer::new(layout, DoubleClick::default());
    if let Some(sym) = c.hover {
        let at = layout.symbol(sym);
        pointer.moved(at.x, at.y);
    }
    pointer.chrome(overlay)
}

/// How often a bench types at the prompt: a character every this many frames (six a second at
/// 60), so some frames prepare the text and most draw the text prepared before, as when typing.
pub const BENCH_TYPING_EVERY: usize = 10;

/// A bench's frame `frame`: the shell resized to the grid and asked for its view, as the window
/// asks it every frame; a character typed every [`BENCH_TYPING_EVERY`] frames, and the line
/// started again once it is long.
pub fn bench_frame(shell: &mut Shell, frame: usize, grid: (usize, usize)) -> xiu_core::shell::View {
    shell.resize(grid.0, grid.1);
    if frame > 0 && frame.is_multiple_of(BENCH_TYPING_EVERY) {
        if shell.input().0.chars().count() >= 60 {
            for _ in 0..60 {
                shell.key(Key::Backspace);
            }
        } else {
            shell.key(Key::Text("x".into()));
        }
    }
    shell.view()
}

/// Draws the snapshot and writes it; the process's exit code.
pub fn run(args: &Snapshot) -> i32 {
    let _timed = xiu_core::timed::Timed::new("the snapshot"); // its whole time in the log
    let order = attempt_order(std::env::var(BACKEND_ENV).ok().as_deref());
    #[cfg(feature = "page")]
    let page = match args.page.as_deref().map(crate::page::load).transpose() {
        Ok(source) => source.map(|source| (source, args.scroll)),
        Err(why) => {
            complain(&format!("liminal-xiu: {why}"));
            return EXIT_NOT_WRITTEN;
        }
    };
    let glyphs = Box::new(system_glyphs(args.scale));
    // the shell, kept for a bench's frames: each asks it again, as the window does
    let kept: std::cell::RefCell<Option<Shell>> = std::cell::RefCell::new(None);
    let drawn = snapshot(
        crate::schemes::compiled(),
        || {
            let kept = kept.borrow();
            kept.as_ref().and_then(|s| s.scheme().map(str::to_string))
        },
        &order,
        args.size,
        args.scale,
        args.time,
        glyphs,
        |backend, adapter, grid| {
            let info = ShellInfo {
                version: xiu_command::VERSION.to_string(),
                renderer: backend.to_string(),
                adapter: adapter.to_string(),
                account: account::os_account(),
            };
            let shell = typed_shell(info, &args.typed, grid, args.animation, args.overlay);
            let chrome = snapshot_chrome(shell.overlay(), &args.controls, args.size, args.scale);
            let first = (
                shell.view(),
                shell.animation() && shell.scheme().is_some(),
                chrome,
            );
            *kept.borrow_mut() = Some(shell);
            first
        },
        args.bench.map(|seconds| {
            let bench = Bench {
                seconds,
                hz: 60.0,
                cpu: crate::os::process_cpu_time,
            };
            (bench, |frame, grid| {
                let mut kept = kept.borrow_mut();
                let shell = kept.as_mut().expect("the snapshot's shell is made first");
                bench_frame(shell, frame, grid)
            })
        }),
        #[cfg(feature = "page")]
        page,
    );
    let picture = match drawn {
        Ok(p) => p,
        Err(e) => {
            complain(&format!("liminal-xiu: the snapshot was not drawn: {e}"));
            return crate::window::EXIT_NO_RENDERER;
        }
    };
    match write_png(&args.path, &picture) {
        Ok(()) => {
            say(&format!(
                "wrote {} ({}x{}, {} on {})",
                args.path.display(),
                picture.width,
                picture.height,
                picture.backend,
                picture.adapter
            ));
            if let Some(report) = &picture.bench {
                say(&report.line());
            }
            0
        }
        Err(e) => {
            complain(&format!(
                "liminal-xiu: {} was not written: {e}",
                args.path.display()
            ));
            EXIT_NOT_WRITTEN
        }
    }
}

/// Writes RGBA pixels to `path` as an 8-bit sRGB PNG.
pub fn write_png(path: &Path, picture: &Picture) -> Result<(), String> {
    let file = File::create(path).map_err(|e| e.to_string())?;
    encode_png(BufWriter::new(file), picture)
}

/// Encodes RGBA pixels as an 8-bit sRGB PNG into `out`.
pub fn encode_png(out: impl Write, picture: &Picture) -> Result<(), String> {
    let mut encoder = png::Encoder::new(out, picture.width, picture.height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_source_srgb(png::SrgbRenderingIntent::Perceptual);
    let mut writer = encoder.write_header().map_err(|e| e.to_string())?;
    writer
        .write_image_data(&picture.rgba)
        .map_err(|e| e.to_string())?;
    writer.finish().map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use xiu_core::RenderBackend;

    fn info() -> ShellInfo {
        ShellInfo {
            version: "0.22.0".into(),
            renderer: "Vulkan".into(),
            adapter: String::new(),
            account: "me".into(),
        }
    }

    #[test]
    fn each_typed_line_is_entered_and_the_prompt_follows() {
        let typed = vec!["echo 修 mixed".to_string(), "whoami".to_string()];
        let view = typed_shell(info(), &typed, (80, 24), true, true).view();
        let rows: Vec<&str> = view.rows.iter().map(|r| r.text.as_str()).collect();
        assert_eq!(
            rows,
            [
                "Liminal 修 0.22.0",
                "λ echo 修 mixed",
                "修 mixed",
                "λ whoami",
                "me",
                "λ "
            ]
        );
        assert!(view.cursor.is_some());
    }

    #[test]
    fn a_bench_types_every_few_frames_and_asks_the_view_each_frame() {
        let mut shell = typed_shell(info(), &[], (80, 24), true, true);
        let mut changed = 0;
        let mut last = shell.view();
        for frame in 0..100 {
            let view = bench_frame(&mut shell, frame, (80, 24));
            if view != last {
                changed += 1;
            }
            last = view;
        }
        assert_eq!(changed, 99 / BENCH_TYPING_EVERY);
        assert_eq!(shell.input().0, "x".repeat(99 / BENCH_TYPING_EVERY));
    }

    #[test]
    fn exit_in_a_snapshot_stops_the_typing() {
        let typed = vec!["exit".to_string(), "echo never".to_string()];
        let shell = typed_shell(info(), &typed, (80, 24), true, true);
        assert!(shell.lines().all(|l| !l.text.contains("never")));
    }

    #[test]
    fn a_snapshot_starts_hidden_and_overlay_shows_the_text_first() {
        let typed = vec!["echo never".to_string(), "overlay on".to_string()];
        let hidden = typed_shell(info(), &typed, (80, 24), true, false);
        assert!(!hidden.overlay());
        let v = hidden.view();
        assert!(v.rows.is_empty() && v.cursor.is_none());
        assert!(hidden.lines().all(|l| !l.text.contains("never")));
        // shown first: the typed lines reach it, and a typed `overlay off` hides it again
        let shown = typed_shell(info(), &typed[..1], (80, 24), true, true);
        assert!(shown.overlay() && shown.lines().any(|l| l.text == "never"));
        let off = vec!["overlay off".to_string()];
        assert!(!typed_shell(info(), &off, (80, 24), true, true).overlay());
    }

    #[test]
    fn the_animation_is_as_the_command_line_says_until_mystify_is_typed() {
        assert!(typed_shell(info(), &[], (80, 24), true, true).animation());
        assert!(!typed_shell(info(), &[], (80, 24), false, true).animation());
        let off = vec!["mystify off".to_string()];
        assert!(!typed_shell(info(), &off, (80, 24), true, true).animation());
        let on = vec!["mystify on".to_string()];
        assert!(typed_shell(info(), &on, (80, 24), false, true).animation());
    }

    #[test]
    fn a_snapshot_has_the_schemes_and_a_typed_scheme_set_chooses_one() {
        // Registration makes the demos available without selecting one.
        let shell = typed_shell(info(), &[], (80, 24), true, true);
        assert_eq!(shell.scheme(), None);
        let typed = vec![
            "scheme list".to_string(),
            "scheme set mystify".to_string(),
            "scheme set nothing".to_string(),
        ];
        let shell = typed_shell(info(), &typed, (80, 24), true, true);
        assert_eq!(shell.scheme(), Some("mystify"));
        let said: Vec<&str> = shell.lines().map(|l| l.text.as_str()).collect();
        assert!(
            said.iter()
                .any(|l| l.starts_with("* none ") && l.contains("(default)")),
            "{said:?}"
        );
        assert!(said.iter().any(|l| l.starts_with("  mystify ")), "{said:?}");
        assert!(said.contains(&"scheme: no scheme called nothing (scheme list lists them)"));
        let back = vec![
            "scheme set mystify".to_string(),
            "scheme set ball".to_string(),
        ];
        assert_eq!(
            typed_shell(info(), &back, (80, 24), true, true).scheme(),
            Some("ball")
        );
    }

    #[test]
    fn the_snapshot_s_controls_are_as_the_command_line_says() {
        use xiu_core::controls::{Look, Symbol};
        let lit = |c: Chrome| Symbol::ALL.map(|sym| c.lit(sym));
        for (size, scale) in [((480, 96), 1.0), ((480, 96), 2.0), ((960, 540), 1.5)] {
            let chrome =
                |overlay: bool, c: &SnapshotControls| snapshot_chrome(overlay, c, size, scale);
            // all three coloured, the circle as the text is shown
            let native = chrome(false, &SnapshotControls::default());
            assert_eq!(native, Chrome::at_start(false));
            assert_eq!(lit(native), [false, true, true, true]);
            assert_eq!(
                lit(chrome(true, &SnapshotControls::default())),
                [true, true, true, true]
            );
            // maximised: the square's restore mark
            let max = SnapshotControls {
                maximised: true,
                ..SnapshotControls::default()
            };
            assert!(chrome(true, &max).restore);
            assert!(!native.restore);
            // the mouse over each symbol: brighter where a press acts, never the circle
            for sym in Symbol::ALL {
                let lights = sym != Symbol::Circle;
                let over = SnapshotControls {
                    hover: Some(sym),
                    ..SnapshotControls::default()
                };
                let c = chrome(true, &over);
                assert_eq!(c.hover, lights.then_some(sym), "{scale} {sym:?}");
                assert_eq!(c.look(sym) == Look::Hover, lights, "{scale} {sym:?}");
            }
        }
    }

    #[test]
    fn a_picture_is_encoded_as_a_png_it_can_be_read_back_from() {
        let picture = Picture {
            width: 2,
            height: 1,
            rgba: vec![255, 0, 0, 255, 0, 0, 255, 255],
            backend: RenderBackend::Vulkan,
            adapter: "stand-in".into(),
            bench: None,
        };
        // in memory: a test writes no file
        let mut bytes = Vec::new();
        encode_png(&mut bytes, &picture).unwrap();
        let decoder = png::Decoder::new(std::io::Cursor::new(bytes));
        let mut reader = decoder.read_info().unwrap();
        let mut pixels = vec![0; reader.output_buffer_size().unwrap()];
        let frame = reader.next_frame(&mut pixels).unwrap();
        assert_eq!((frame.width, frame.height), (2, 1));
        assert_eq!(&pixels[..8], &picture.rgba[..]);
    }
}
