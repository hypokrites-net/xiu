//! The executable's command line: with no argument it opens the window; `--version` and
//! `--help` print and end; `--snapshot` draws the shell off-screen into a PNG, for checks on a
//! computer whose screen cannot be looked at (locked, or none).

use std::path::PathBuf;

use crate::controls::Symbol;

/// The snapshot's size when `--size` is not given.
pub const SNAPSHOT_SIZE: (u32, u32) = (960, 540);
/// The largest side a snapshot may have.
pub const SNAPSHOT_MAX_SIDE: u32 = 8192;
/// The animation's time a snapshot draws when `--time` is not given, in seconds.
pub const SNAPSHOT_TIME: f64 = 2.0;
/// The latest `--time` taken, in seconds (a day).
pub const SNAPSHOT_MAX_TIME: f64 = 86_400.0;

/// What the command line asks for.
#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    /// Open the window, optionally showing a local page.
    Window {
        animation: bool,
        page: Option<PathBuf>,
    },
    Version,
    Help,
    Snapshot(Snapshot),
}

/// A snapshot: the shell drawn off-screen, each line of `typed` typed and Enter pressed after it.
#[derive(Clone, Debug, PartialEq)]
pub struct Snapshot {
    pub path: PathBuf,
    pub page: Option<PathBuf>,
    /// The requested page scroll in CSS pixels. The renderer clamps it after layout.
    pub scroll: f32,
    pub size: (u32, u32),
    pub scale: f64,
    pub typed: Vec<String>,
    /// Whether the animation is drawn behind the text (`--no-animation`: not).
    pub animation: bool,
    /// Whether the shell's text is shown (`--overlay`: as in the window) before anything is typed;
    /// else it is hidden, as after a click on the circle, and nothing typed reaches the shell.
    pub overlay: bool,
    /// The animation's time drawn, in seconds (`--time`): the same picture each time.
    pub time: f64,
    /// `--bench SECONDS`: after the picture, frames drawn for this long at 60 a second, and
    /// what they cost printed.
    pub bench: Option<f64>,
    /// The window's controls, the triangle, the square and the X.
    pub controls: SnapshotControls,
}

/// The controls in a snapshot (the triangle, the square and the X), drawn as in the window.
/// `--maximised` draws the window maximised, the square as its restore mark, and `--hover SYMBOL`
/// the mouse over a symbol (brighter where a press there would act).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SnapshotControls {
    /// The window maximised: the square's restore mark.
    pub maximised: bool,
    /// The mouse over this symbol's centre.
    pub hover: Option<Symbol>,
}

/// The symbol `--hover` names: circle, triangle, square or x (or cross, the X's own name).
fn parse_symbol(text: &str) -> Result<Symbol, String> {
    match text.trim().to_ascii_lowercase().as_str() {
        "circle" => Ok(Symbol::Circle),
        "triangle" => Ok(Symbol::Triangle),
        "square" => Ok(Symbol::Square),
        "x" | "cross" => Ok(Symbol::Cross),
        _ => Err(format!(
            "--hover {text:?} is not a symbol (circle, triangle, square or x)"
        )),
    }
}

/// The line `--version` prints.
pub fn version_line(version: &str) -> String {
    format!("liminal-xiu {version}")
}

/// What `--help` prints; `pages` is whether this Xiu shows local pages.
pub fn help_text(version: &str, pages: bool) -> String {
    let [first, away, window, snapshot, scroll] = if pages {
        [
            ".
                             Without such a list tab 1 is a page on which you choose the session",
            " A click on λ while the console is in front puts it away.",
            "
  liminal-xiu [--no-animation] --page FILE.html
                             open a local HTML page in tab 1, below the four symbols; or, as
                             --page https://HOST/..., a page of a site that Xiu shows itself
                             (Menu, Sessions & Preferences, Sites in Xiu)",
            "
                            [--page FILE.html|https://... [--scroll Y]]",
            " With --page, Y scrolls down in CSS pixels (default 0).
                             Pages use local files from the page's folder and run no scripts.",
        ]
    } else {
        [""; 5]
    };
    format!(
        "liminal-xiu {version}: Liminal 修, a terminal in a window of its own

Usage:
  liminal-xiu                open the window with your shell ready behind λ. The profiles of
                             the startup list open as tabs, and are shown at once{first}
  liminal-xiu --no-animation open it without the scheme moving behind the text{window}
  liminal-xiu --classic      draw Xiu as text inside this terminal (Classic mode)
  liminal-xiu --version      print the version and end
  liminal-xiu --help         print this and end
  liminal-xiu --snapshot FILE.png [--size WxH] [--scale S] [--time T] [--no-animation]
                            [--overlay] [--type TEXT]...
                            [--maximised] [--hover circle|triangle|square|x]{snapshot}
                             draw Root (see below) off-screen, without a window, with the same
                             renderer, and write it to FILE.png ({w}x{h} at scale 1 unless said):
                             its text hidden (the grey circle), unless --overlay shows it as the
                             window does (the red circle); each --type is then typed at the prompt
                             and Enter pressed after it (not while it is hidden); the animation
                             behind the text as it is T seconds in ({t} unless said);
                             --maximised draws the window maximised, the square as its restore
                             mark; --hover the mouse over a symbol.{scroll}
  ... --bench SECONDS        then draw frames off-screen for SECONDS at 60 a second, as the window
                             does while the animation runs (the text asked for each frame, a
                             character typed six times a second: drawn with --overlay), and print
                             what they cost

The window's own shell is its console. It has no tab: λ at the left of the row of tabs goes there, and
is red while it is in front. As a tab number it is 0: xiu tab 0. The tabs are the sessions you start or connect to.{away}
Root is Xiu's own command line. Menu, Commands of Xiu opens it, and so does Ctrl+Shift+X or xiu root.
Its commands include help, clear, echo, open, tab, profile, scheme, mystify and exit; help lists them
all. From a shell in the window, the program xiu gives most of them: xiu --help.
The startup list holds the profiles that open with the window. It belongs to no single profile:
\"profile set NAME startup work,default\" sets it, whatever NAME is, and \"profile list\" prints it.
Four symbols sit in the upper-left corner, left to right: a circle, a triangle, a square and an X.
The red circle hides the text and the grey one shows it (click or tap it, or press F13 or
Ctrl+Shift+`). The window opens with it hidden, and nothing typed then reaches a shell. The row of
tabs stays: a click on λ or on a tab shows the text with it.
The other three are the window's controls: the green triangle minimises the window, the blue square
maximises it or restores it (two offset squares while maximised), and the yellow X closes it; the
one under the mouse brightens. F14, F15 and F16 press these three. A finger held on the triangle,
the square or the X for half a second or longer is a long press and does nothing. The window is
moved by its top strip (a double click there maximises or restores it) and resized from its edges.

Environment:
  LIMINAL_XIU_BACKEND=vulkan|gl   try that renderer only (Vulkan first, then OpenGL, unless said)
  LIMINAL_XIU_STATE=<folder>      keep the window's place and the profiles in <folder>/window.toml
                                  and <folder>/profiles.txt
  LIMINAL_XIU_WINDOW=wayland|x11  on Linux open only this kind of window
  RUST_LOG=debug                  log more to standard error, but nothing that is typed or printed
",
        w = SNAPSHOT_SIZE.0,
        h = SNAPSHOT_SIZE.1,
        t = SNAPSHOT_TIME
    )
}

/// Reads the arguments (without the program's name); `pages` is whether this Xiu shows local pages.
pub fn parse<I, S>(args: I, pages: bool) -> Result<Command, String>
where
    I: IntoIterator<Item = S>,
    S: Into<String>,
{
    let args: Vec<String> = args.into_iter().map(Into::into).collect();
    match args.first().map(String::as_str).unwrap_or("") {
        "--version" | "-V" if args.len() == 1 => Ok(Command::Version),
        "--help" | "-h" if args.len() == 1 => Ok(Command::Help),
        first @ ("--version" | "-V" | "--help" | "-h") => {
            Err(format!("{first} takes no other argument"))
        }
        _ => parse_display(&args, pages),
    }
}

fn parse_display(args: &[String], pages: bool) -> Result<Command, String> {
    let mut path = None;
    let mut page = None;
    let mut scroll = None;
    let mut snapshot_only = false;
    let mut size = SNAPSHOT_SIZE;
    let mut scale = 1.0;
    let mut typed = Vec::new();
    let mut animation = true;
    let mut overlay = false;
    let mut time = SNAPSHOT_TIME;
    let mut bench = None;
    let mut controls = SnapshotControls::default();
    let mut i = 0;
    while i < args.len() {
        let flag = args[i].as_str();
        snapshot_only |= !matches!(flag, "--page" | "--no-animation");
        // the flags that take no value
        let mut alone = true;
        match flag {
            "--no-animation" => animation = false,
            "--overlay" => overlay = true,
            "--maximised" => controls.maximised = true,
            _ => alone = false,
        }
        if alone {
            i += 1;
            continue;
        }
        let value = || {
            args.get(i + 1)
                .cloned()
                .ok_or_else(|| format!("{flag} needs a value"))
        };
        match flag {
            "--snapshot" => path = Some(PathBuf::from(value()?)),
            "--page" | "--scroll" if !pages => {
                return Err(format!("{flag}: this Xiu was built without HTML pages"));
            }
            "--page" => {
                let file = value()?;
                if file.is_empty() || file.starts_with("--") {
                    return Err("--page needs a file name".into());
                }
                if page.replace(PathBuf::from(file)).is_some() {
                    return Err("--page may be given only once".into());
                }
            }
            "--scroll" => {
                let y = value()?;
                scroll = Some(
                    y.parse::<f32>()
                        .ok()
                        .filter(|y| y.is_finite() && *y >= 0.0)
                        .ok_or_else(|| {
                            format!(
                                "--scroll {y:?} needs a finite, nonnegative distance in CSS pixels"
                            )
                        })?,
                );
            }
            "--size" => size = parse_size(&value()?)?,
            "--scale" => scale = parse_scale(&value()?)?,
            "--type" => typed.push(value()?),
            "--time" => time = parse_time(&value()?)?,
            "--bench" => bench = Some(parse_bench(&value()?)?),
            "--hover" => controls.hover = Some(parse_symbol(&value()?)?),
            other => return Err(format!("unknown argument {other:?} (--help lists them)")),
        }
        i += 2;
    }
    if !snapshot_only {
        return Ok(Command::Window { animation, page });
    }
    if scroll.is_some() && page.is_none() {
        return Err("--scroll requires --page FILE.html and --snapshot FILE.png".into());
    }
    let path = path.ok_or(
        "--size, --scale, --time, --bench, --overlay, --type, --scroll, --maximised \
         and --hover go with --snapshot FILE.png",
    )?;
    if path.as_os_str().is_empty() {
        return Err("--snapshot needs a file name".into());
    }
    Ok(Command::Snapshot(Snapshot {
        path,
        page,
        scroll: scroll.unwrap_or(0.0),
        size,
        scale,
        typed,
        animation,
        overlay,
        time,
        bench,
        controls,
    }))
}

fn parse_bench(text: &str) -> Result<f64, String> {
    text.trim()
        .parse::<f64>()
        .ok()
        .filter(|s| s.is_finite() && (0.1..=600.0).contains(s))
        .ok_or_else(|| format!("--bench {text:?} is not a number of seconds from 0.1 to 600"))
}

fn parse_time(text: &str) -> Result<f64, String> {
    text.trim()
        .parse::<f64>()
        .ok()
        .filter(|t| t.is_finite() && (0.0..=SNAPSHOT_MAX_TIME).contains(t))
        .ok_or_else(|| {
            format!("--time {text:?} is not a number of seconds from 0 to {SNAPSHOT_MAX_TIME}")
        })
}

/// "WxH", each side 1 to [`SNAPSHOT_MAX_SIDE`].
pub fn parse_size(text: &str) -> Result<(u32, u32), String> {
    let bad =
        || format!("--size {text:?} is not WxH (two whole numbers, 1 to {SNAPSHOT_MAX_SIDE})");
    let (w, h) = text.trim().split_once(['x', 'X']).ok_or_else(bad)?;
    let side = |s: &str| {
        s.trim()
            .parse::<u32>()
            .ok()
            .filter(|v| (1..=SNAPSHOT_MAX_SIDE).contains(v))
    };
    match (side(w), side(h)) {
        (Some(w), Some(h)) => Ok((w, h)),
        _ => Err(bad()),
    }
}

fn parse_scale(text: &str) -> Result<f64, String> {
    text.trim()
        .parse::<f64>()
        .ok()
        .filter(|s| s.is_finite() && (0.5..=4.0).contains(s))
        .ok_or_else(|| format!("--scale {text:?} is not a number from 0.5 to 4"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse<S: Into<String>>(args: impl IntoIterator<Item = S>) -> Result<Command, String> {
        super::parse(args, true)
    }

    #[test]
    fn a_build_without_pages_does_not_offer_them() {
        let window = ["--page", "a.html"];
        let snapshot = ["--snapshot", "a.png", "--page", "a.html"];
        assert!(super::parse(window, true).is_ok() && super::parse(snapshot, true).is_ok());
        for args in [&window[..], &snapshot] {
            let why = super::parse(args.iter().copied(), false).unwrap_err();
            assert!(why.contains("without HTML pages"), "{why}");
        }
        assert!(super::parse(["--no-animation"], false).is_ok());
        let (with, without) = (help_text("1", true), help_text("1", false));
        for word in ["--page", "--scroll", "HTML"] {
            assert!(with.contains(word) && !without.contains(word), "{word}");
        }
        assert!(without.lines().all(|l| with.contains(l)));
    }

    #[test]
    fn no_argument_opens_the_window() {
        assert_eq!(
            parse(Vec::<String>::new()),
            Ok(Command::Window {
                animation: true,
                page: None
            })
        );
        assert_eq!(
            parse(["--no-animation"]),
            Ok(Command::Window {
                animation: false,
                page: None
            })
        );
    }

    #[test]
    fn window_and_snapshot_can_open_a_page() {
        for (flags, animation) in [
            (&["--page", "a b.html"][..], true),
            (&["--no-animation", "--page", "a b.html"], false),
            (&["--page", "a b.html", "--no-animation"], false),
        ] {
            assert_eq!(
                parse(flags.iter().copied()),
                Ok(Command::Window {
                    animation,
                    page: Some("a b.html".into()),
                })
            );
        }
        let Ok(Command::Snapshot(s)) = parse([
            "--scroll",
            "12.5",
            "--snapshot",
            "out.png",
            "--page",
            "a.html",
        ]) else {
            panic!("expected a page snapshot")
        };
        assert_eq!((s.page, s.scroll), (Some("a.html".into()), 12.5));
    }

    /// A web address reaches the window or the snapshot as it was given: which sites are shown is not decided here.
    #[test]
    fn a_web_address_goes_to_the_window_and_to_a_snapshot() {
        let page = "https://a.test/b?c";
        let Ok(Command::Window { page: got, .. }) = parse(["--page", page]) else {
            panic!("expected a window")
        };
        assert_eq!(got.unwrap().to_str(), Some(page));
        let Ok(Command::Snapshot(got)) = parse(["--snapshot", "s.png", "--page", page]) else {
            panic!("expected a snapshot")
        };
        assert_eq!(got.page.unwrap().to_str(), Some(page));
    }

    #[test]
    fn page_flags_reject_missing_duplicate_or_invalid_values() {
        for flags in [
            &["--page"][..],
            &["--page", ""],
            &["--page", "--no-animation"],
            &["--page", "a", "--page", "b"],
            &["--snapshot", "s", "--page", "a", "--page", "b"],
            &["--snapshot", "s", "--scroll", "0"],
            &["--scroll", "0", "--page", "a"],
            &["--snapshot", "s", "--page", "a", "--scroll", "-1"],
            &["--snapshot", "s", "--page", "a", "--scroll", "NaN"],
        ] {
            assert!(parse(flags.iter().copied()).is_err(), "{flags:?}");
        }
    }

    #[test]
    fn version_and_help_stand_alone() {
        assert_eq!(parse(["--version"]), Ok(Command::Version));
        assert_eq!(parse(["-V"]), Ok(Command::Version));
        assert_eq!(parse(["--help"]), Ok(Command::Help));
        assert_eq!(parse(["-h"]), Ok(Command::Help));
        assert!(parse(["--version", "x"]).is_err());
        assert_eq!(version_line("0.22.0"), "liminal-xiu 0.22.0");
        let help = help_text("0.22.0", true);
        assert!(help.starts_with("liminal-xiu 0.22.0"));
        assert!(help.contains("--snapshot FILE.png [--size WxH]"));
        assert!(help.contains("--no-animation") && help.contains("--time T"));
        assert!(help.contains("mystify") && help.contains("scheme"));
        assert!(
            help.contains("\"profile set NAME startup work,default\" sets it, whatever NAME is")
        );
        assert!(help.contains("liminal-xiu --classic"));
        assert!(help.contains("[--overlay]") && help.contains("The window opens with it hidden"));
        assert!(help.contains("<folder>/window.toml") && help.contains("<folder>/profiles.txt"));
        // the four symbols, left to right
        assert!(help.contains("a circle, a triangle, a square and an X"));
        assert!(!help.contains(" dot"), "the dots are symbols now");
        // the last three are the window's controls
        assert!(help.contains("[--maximised] [--hover circle|triangle|square|x]"));
        let flat = help.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(flat.contains(
            "the green triangle minimises the window, the blue square maximises it or restores \
             it (two offset squares while maximised), and the yellow X closes it"
        ));
        // the restore mark, the hover
        assert!(flat.contains("the one under the mouse brightens."));
        // each has a key
        assert!(flat.contains("(click or tap it, or press F13 or Ctrl+Shift+`)"));
        assert!(flat.contains("F14, F15 and F16 press these three."));
        assert!(!flat.contains(" grey and do nothing"));
        // a long press
        assert!(flat.contains(
            "A finger held on the triangle, the square or the X for half a second or longer is a \
             long press and does nothing."
        ));
        for gone in ["--controls", "--press", "--square", "--cross"] {
            assert!(!help.contains(gone), "{gone}");
        }
        assert!(!flat.contains("no job yet") && !flat.contains("top-right"));
    }

    #[test]
    fn a_snapshot_takes_its_file_size_scale_and_typed_lines() {
        let c = parse([
            "--snapshot",
            "out.png",
            "--size",
            "1280x720",
            "--type",
            "echo 修 mixed",
            "--scale",
            "1.5",
            "--type",
            "whoami",
        ]);
        assert_eq!(
            c,
            Ok(Command::Snapshot(Snapshot {
                path: "out.png".into(),
                page: None,
                scroll: 0.0,
                size: (1280, 720),
                scale: 1.5,
                typed: vec!["echo 修 mixed".into(), "whoami".into()],
                animation: true,
                overlay: false,
                time: SNAPSHOT_TIME,
                bench: None,
                controls: SnapshotControls::default(),
            }))
        );
        let c = parse(["--snapshot", "a b.png"]);
        assert_eq!(
            c,
            Ok(Command::Snapshot(Snapshot {
                path: "a b.png".into(),
                page: None,
                scroll: 0.0,
                size: SNAPSHOT_SIZE,
                scale: 1.0,
                typed: vec![],
                animation: true,
                overlay: false,
                time: SNAPSHOT_TIME,
                bench: None,
                controls: SnapshotControls::default(),
            }))
        );
        let c = parse(["--no-animation", "--snapshot", "b.png", "--time", "7.25"]);
        let Ok(Command::Snapshot(s)) = c else {
            panic!("{c:?}")
        };
        assert_eq!((s.animation, s.time), (false, 7.25));
        let Ok(Command::Snapshot(s)) = parse(["--snapshot", "c.png", "--time", "0"]) else {
            panic!()
        };
        assert_eq!((s.animation, s.time), (true, 0.0));
        let Ok(Command::Snapshot(s)) = parse(["--snapshot", "d.png", "--bench", "10"]) else {
            panic!()
        };
        assert_eq!(s.bench, Some(10.0));
        // hidden, unless --overlay shows the text
        let Ok(Command::Snapshot(s)) = parse(["--snapshot", "e.png", "--overlay", "--type", "ls"])
        else {
            panic!()
        };
        assert!(s.overlay && s.animation);
        assert_eq!(s.typed, ["ls"]);
        assert!(
            parse(["--overlay"]).is_err(),
            "--overlay goes with --snapshot"
        );
        for bad in ["0", "-1", "601", "x", "NaN"] {
            assert!(
                parse(["--snapshot", "a.png", "--bench", bad]).is_err(),
                "{bad}"
            );
        }
    }

    #[test]
    fn the_caption_buttons_and_lit_symbols_flags_are_gone() {
        // there are no caption buttons, and the square and the X are lit by what they can do, not
        // by a click
        for gone in [
            &["--controls"][..],
            &["--maximized"],
            &["--square"],
            &["--cross"],
            &["--press", "maximise"],
            &["--as-browser"],
        ] {
            let mut args = vec!["--snapshot", "a.png"];
            args.extend_from_slice(gone);
            let err = parse(args).unwrap_err();
            assert!(err.contains("unknown argument"), "{gone:?}: {err}");
        }
        // --hover names a symbol now, not a caption button
        let err = parse(["--snapshot", "a.png", "--hover", "close"]).unwrap_err();
        assert!(err.contains("is not a symbol"), "{err}");
    }

    /// A snapshot draws the window maximised and the mouse over a symbol.
    #[test]
    fn a_snapshot_draws_the_window_maximised_and_the_mouse_over_a_symbol() {
        let c = parse(["--snapshot", "a.png", "--maximised", "--hover", "X"]);
        let Ok(Command::Snapshot(s)) = c else {
            panic!("{c:?}")
        };
        assert_eq!(
            s.controls,
            SnapshotControls {
                maximised: true,
                hover: Some(Symbol::Cross),
            }
        );
        for (name, sym) in [
            ("circle", Symbol::Circle),
            ("triangle", Symbol::Triangle),
            ("square", Symbol::Square),
            ("x", Symbol::Cross),
            ("cross", Symbol::Cross),
        ] {
            let c = parse(["--hover", name, "--snapshot", "b.png"]);
            let Ok(Command::Snapshot(s)) = c else {
                panic!("{c:?}")
            };
            assert_eq!(s.controls.hover, Some(sym), "{name}");
            assert!(!s.controls.maximised);
        }
        assert!(
            parse(["--snapshot", "e.png", "--hover"])
                .unwrap_err()
                .contains("needs a value")
        );
        assert!(parse(["--maximised"]).unwrap_err().contains("--snapshot"));
        assert!(parse(["--hover", "x"]).unwrap_err().contains("--snapshot"));
    }

    #[test]
    fn wrong_arguments_are_refused_in_words() {
        assert!(parse(["--snapshot"]).unwrap_err().contains("needs a value"));
        assert!(
            parse(["--size", "10x10"])
                .unwrap_err()
                .contains("go with --snapshot")
        );
        assert!(
            parse(["--snapshot", "a.png", "--bogus", "1"])
                .unwrap_err()
                .contains("--bogus")
        );
        assert!(parse(["--snapshot", ""]).is_err());
        assert!(parse(["--snapshot", "a.png", "--scale", "9"]).is_err());
        assert!(parse(["--snapshot", "a.png", "--scale", "NaN"]).is_err());
        for bad in ["-1", "NaN", "inf", "x", "86401"] {
            assert!(
                parse(["--snapshot", "a.png", "--time", bad]).is_err(),
                "{bad}"
            );
        }
        assert!(parse(["--snapshot", "a.png", "--time"]).is_err());
        assert!(parse(["--no-animation", "--version"]).is_err());
    }

    #[test]
    fn a_size_is_two_whole_numbers_within_the_limit() {
        assert_eq!(parse_size("640x480"), Ok((640, 480)));
        assert_eq!(parse_size(" 640 X 480 "), Ok((640, 480)));
        for bad in ["640", "0x10", "10x0", "x", "-1x5", "8193x10", "1.5x2", ""] {
            assert!(parse_size(bad).is_err(), "{bad}");
        }
    }
}
