//! Pop-ups that lie on each other, over the text of a tab that stays visible around them.
use super::{TestConsole, advance_at, compare::pending_reference, headless_device, pixel, term};
use crate::Widgets;
use crate::paint::chrome::menu_layout;
use xiu_core::menu::{self, Action, Layout, Menu, MenuItem, Scope, window_menu};
use xiu_term::Term;

const GROUND: [u8; 4] = [17, 94, 66, 255];
const PANEL: [u8; 4] = [28, 33, 42, 255];
const FOCUS: [u8; 4] = [30, 44, 66, 255];
const RING: [u8; 4] = [120, 170, 230, 255];
const EDGE: [u8; 4] = [112, 122, 138, 255];
const INK: [u8; 4] = [240, 241, 244, 255];
const DIM: [u8; 4] = [164, 169, 177, 255];

/// A tab whose every cell has a ground of its own colour, so that what is not covered shows.
fn ground(cols: usize, rows: usize) -> Term {
    let mut grid = term(cols, rows);
    grid.advance(b"\x1b[?25l\x1b[48;2;17;94;66m");
    let line = " ".repeat(cols);
    for row in 0..rows {
        advance_at(&mut grid, row, &line);
    }
    grid
}

/// The window's menu with a second submenu under View, and both of them open.
fn two_submenus(long: &str) -> Menu {
    let item = |id, label: &str, action| MenuItem::new(id, label, Scope::Window, action);
    let mut size = item("test.size", "Text size", Action::Submenu);
    size.children = vec![
        item("test.larger", "Larger", Action::ToggleText),
        item("test.smaller", "Smaller", Action::ToggleText),
        item("test.reset", "Reset", Action::ToggleText),
    ];
    let mut menu = window_menu();
    menu.items[2].label = long.into();
    // Beside the one row that these pictures need.
    menu.items[1].children.truncate(1);
    menu.items[1].children.push(size);
    assert_eq!(menu::activate(&mut menu, 1), menu::MenuOutcome::Stay);
    assert_eq!(menu::activate(&mut menu, 1), menu::MenuOutcome::Stay);
    assert_eq!(menu.depth(), 2);
    menu
}

fn chain(layout: &Layout) -> Vec<&Layout> {
    let mut all: Vec<_> = layout.chain().collect();
    all.reverse();
    all
}

#[test]
fn submenus_lie_beside_their_rows_with_edges_over_a_tab_that_stays_visible() {
    let Some(gpu) = headless_device() else { return };
    let grid = ground(72, 20);
    let menu = two_submenus("Help");
    for (high_contrast, name) in [(false, "popup-chain"), (true, "popup-chain-contrast")] {
        let mut scene = TestConsole::new(&gpu, &grid, 1., 5 * 512 * 512);
        scene.painter.high_contrast = high_contrast;
        let cell = scene.painter.cell();
        let layout = menu_layout(&menu, scene.size, cell, 1.);
        scene.full_frame(
            &gpu,
            &grid,
            Widgets {
                menu: Some((&menu, &layout)),
                ..Default::default()
            },
        );
        let pixels = scene.pixels(&gpu, false);
        let at = |x, y| pixel(&pixels, scene.size.0, x, y);
        let all = chain(&layout);
        let [root, view, size] = all[..] else {
            panic!("three pop-ups")
        };
        // Each to the right of the row that opened it, one column on its parent.
        for (parent, child) in [(root, view), (view, size)] {
            assert_eq!(
                child.panel.x,
                parent.panel.x + parent.panel.width - cell.width
            );
            assert_eq!(child.panel.y, parent.focus.y);
        }
        if high_contrast {
            // No shadow: two pixels of white edge, then the tab's own ground at once.
            let r = size.panel;
            let y = r.y + r.height / 2;
            assert_eq!(at(r.x + r.width + 1, y), [255; 4]);
            assert_eq!(at(r.x + r.width + 2, y), GROUND);
            assert_eq!(at(r.x + r.width / 2, r.y + r.height + 2), GROUND);
            assert_eq!(at(root.panel.x + 1, root.panel.y + 1), [0, 0, 0, 255]);
        } else {
            // The edge around each, also where it lies on its parent.
            for l in &all {
                let r = l.panel;
                assert_eq!(at(r.x - 1, r.y + r.height / 2), EDGE);
                assert_eq!(at(r.x + 1, r.y + 1), PANEL);
            }
            // The shadow is darker than the ground, and ends: the tab shows as it is.
            let r = size.panel;
            let y = r.y + r.height / 2;
            let shaded = at(r.x + r.width + 2, y);
            assert!(
                shaded[1] < GROUND[1] && shaded != [0, 0, 0, 255],
                "{shaded:?}"
            );
            assert_eq!(at(r.x + r.width + 8, y), GROUND);
            assert_eq!(at(root.panel.x - 8, root.panel.y + 40), GROUND);
            // The rows that lead on are marked without the ring, which the topmost has.
            for parent in [root, view] {
                let f = parent.focus;
                assert_eq!(at(f.x + 1, f.y + 1), FOCUS);
                let glyph = (f.x + cell.width + cell.width / 2, f.y + f.height / 2);
                assert_eq!(at(glyph.0, glyph.1), INK);
                // its small arrow at the right
                let arrow = f.x + f.width - cell.width - cell.width / 2;
                assert_eq!(at(arrow, f.y + f.height / 2), INK);
            }
            assert_eq!(at(size.focus.x, size.focus.y), RING);
            // The other rows of a parent are dimmed, and still there.
            let other = root.rows[0];
            assert_eq!(
                at(
                    other.x + cell.width + cell.width / 2,
                    other.y + other.height / 2
                ),
                DIM
            );
        }
        pending_reference(&gpu, name, scene.size, &pixels);
    }
}

#[test]
fn a_submenu_without_room_beside_covers_its_parent_and_hides_its_letters() {
    let Some(gpu) = headless_device() else { return };
    let grid = ground(24, 16);
    let menu = two_submenus("A row with many letters");
    let mut scene = TestConsole::new(&gpu, &grid, 1., 5 * 512 * 512);
    let cell = scene.painter.cell();
    let layout = menu_layout(&menu, scene.size, cell, 1.);
    scene.full_frame(
        &gpu,
        &grid,
        Widgets {
            menu: Some((&menu, &layout)),
            ..Default::default()
        },
    );
    let pixels = scene.pixels(&gpu, false);
    let at = |x, y| pixel(&pixels, scene.size.0, x, y);
    let all = chain(&layout);
    let (root, view) = (all[0], all[1]);
    for l in &all {
        assert!(l.panel.x + l.panel.width <= scene.size.0);
        assert!(l.panel.y + l.panel.height <= scene.size.1);
    }
    // No room on either side: over the parent, one row lower, so that the row that leads on
    // stays to be seen.
    assert_eq!(view.panel.y, root.focus.y + root.focus.height);
    assert!(view.panel.x < root.panel.x + root.panel.width - cell.width);
    assert_eq!(at(root.focus.x + 1, root.focus.y + 1), FOCUS);
    // The parent's next row has letters where the submenu has only its ground in the line of
    // its title: the middle of such a letter is the submenu's panel, not the letter.
    let covered = root.rows[2];
    let column = 12;
    let x = covered.x + cell.width + column * cell.width + cell.width / 2;
    let y = covered.y + covered.height / 2;
    assert!(view.title[0].y <= y && y < view.title[0].y + cell.height);
    assert!(view.panel.contains((x.into(), y.into())));
    assert!(view.title_text[0].chars().count() < column as usize);
    assert_eq!(at(x, y), PANEL);
    pending_reference(&gpu, "popup-covering", scene.size, &pixels);
}

#[test]
fn a_panel_of_settings_lies_on_the_text_with_its_title_and_its_cross() {
    use xiu_core::menu::preferences::Preferences;
    use xiu_core::shell::{Shell, ShellInfo};

    let Some(gpu) = headless_device() else { return };
    let shell = Shell::new(ShellInfo {
        version: String::new(),
        renderer: String::new(),
        adapter: String::new(),
        account: String::new(),
    });
    let prefs = Preferences::new(&shell);
    let grid = ground(84, 37);
    let mut scene = TestConsole::new(&gpu, &grid, 1., 5 * 512 * 512);
    let cell = scene.painter.cell();
    let layout = menu_layout(&prefs.menu, scene.size, cell, 1.);
    scene.full_frame(
        &gpu,
        &grid,
        Widgets {
            menu: Some((&prefs.menu, &layout)),
            ..Default::default()
        },
    );
    let pixels = scene.pixels(&gpu, false);
    let at = |x, y| pixel(&pixels, scene.size.0, x, y);
    let panel = layout.panel;
    let cross = layout.close.expect("a panel of settings has a cross");
    assert_eq!(layout.title_text[0], "Sessions & Preferences");
    // The cross is in the title's line at the right, beside the title's own room.
    assert_eq!(cross.x + cross.width, panel.x + panel.width);
    assert_eq!(cross.y, panel.y);
    assert!(cross.x >= layout.title[0].x + layout.title[0].width);
    assert_eq!(
        menu::spot(&layout, (f64::from(cross.x) + 1., f64::from(cross.y) + 1.)),
        Some(menu::Spot::Cross)
    );
    let x = cross.x + cross.width.saturating_sub(cell.width) / 2 + cell.width / 2;
    assert_eq!(at(x, layout.title[0].y + cell.height / 2), INK);
    // Both arrows of a setting are there. With one profile alone they lead nowhere: quiet.
    let row = |id| prefs.menu.items.iter().position(|i| i.id == id).unwrap();
    for (row, colour) in [(row("profile.pick"), DIM), (row("profile.layout"), INK)] {
        for arrow in layout.arrows(row).unwrap() {
            let glyph = arrow.glyph;
            let (x, y) = (glyph.x + glyph.width / 2, glyph.y + glyph.height / 2);
            assert_eq!(at(x, y), colour);
        }
    }
    // Around it the tab, with the panel's edge between.
    assert_eq!(at(panel.x - 1, panel.y + panel.height / 2), EDGE);
    assert_eq!(at(panel.x - 12, panel.y + panel.height / 2), GROUND);
    assert_eq!(
        at(panel.x + panel.width + 12, panel.y + panel.height / 2),
        GROUND
    );
    pending_reference(&gpu, "popup-panel", scene.size, &pixels);
}

/// The lines of the chart of the keyboard as the app writes them, opened from the settings.
fn chart_lines() -> Vec<String> {
    [
        "[Back to Sessions & Preferences]",
        "[System]  US  US-International  UK  German  French AZERTY  Dvorak",
        "Colemak",
        "← → change layout    Esc back",
        "Physical positions · System",
        "[`][1][2][3][4][5][6][7][8][9][0][−][=]",
        "  [Q][W][E][R][T][Y][U][I][O][P][[][]][\\]",
        "   [A][S][D][F][G][H][J][K][L][;][']",
        "    [ISO][Z][X][C][V][B][N][M][,][.][/]",
        "            [  Space  ]",
        "Key scanner",
        "Press a key. Bytes show PTY encoding.",
    ]
    .map(String::from)
    .to_vec()
}

/// The settings on the window's menu, opened from their row in it.
fn settings_on_the_menu(settings: &Menu) -> Menu {
    let mut stack = window_menu();
    let row = |i: &MenuItem| i.action == Action::Preferences;
    stack.focus = stack.items.iter().position(row).unwrap();
    stack.open_child(settings.clone());
    stack
}

/// The chart of the keyboard on the settings, opened from its row in them.
fn chart_on(mut stack: Menu) -> Menu {
    let row = |i: &MenuItem| i.id == "profile.keyboard";
    stack.focus = stack.items.iter().position(row).unwrap();
    stack.open_child(menu::sheet("Keyboard", chart_lines(), 0));
    stack
}

#[test]
fn the_chart_of_the_keyboard_lies_on_the_settings_which_lie_on_their_menu() {
    use xiu_core::menu::preferences::Preferences;
    use xiu_core::shell::{Shell, ShellInfo};

    let Some(gpu) = headless_device() else { return };
    let shell = Shell::new(ShellInfo {
        version: String::new(),
        renderer: String::new(),
        adapter: String::new(),
        account: String::new(),
    });
    let prefs = Preferences::new(&shell);
    let stack = chart_on(settings_on_the_menu(&prefs.menu));
    let grid = ground(104, 32);
    let mut scene = TestConsole::new(&gpu, &grid, 1., 5 * 512 * 512);
    let cell = scene.painter.cell();
    let layout = menu_layout(&stack, scene.size, cell, 1.);
    scene.full_frame(
        &gpu,
        &grid,
        Widgets {
            menu: Some((&stack, &layout)),
            ..Default::default()
        },
    );
    let pixels = scene.pixels(&gpu, false);
    let at = |x, y| pixel(&pixels, scene.size.0, x, y);
    let all = chain(&layout);
    let [menu, settings, chart] = all[..] else {
        panic!("three pop-ups")
    };
    for l in &all {
        assert!(l.panel.x + l.panel.width <= scene.size.0);
        assert!(l.panel.y + l.panel.height <= scene.size.1);
    }
    // The chart: its heading with the cross, all its lines, and no rows to choose.
    assert_eq!(chart.title_text[0], "Keyboard");
    assert_eq!(chart.title_text[1..], chart_lines());
    assert!(chart.rows.is_empty());
    let cross = chart.close.expect("the chart has a cross");
    let x = cross.x + cross.width.saturating_sub(cell.width) / 2 + cell.width / 2;
    assert_eq!(at(x, chart.title[0].y + cell.height / 2), INK);
    assert_eq!(
        at(chart.panel.x - 1, chart.panel.y + chart.panel.height / 2),
        EDGE
    );
    assert_eq!(at(chart.panel.x + 1, chart.panel.y + 1), PANEL);
    let letter = |line: menu::Rect| (line.x + cell.width / 2, line.y + cell.height / 2);
    let heading = letter(chart.title[0]);
    assert_eq!(at(heading.0, heading.1), INK);
    // It lies on the settings, in the middle of the window as they do, and they on the menu,
    // which stays where it was opened.
    let spot = |x: u32, y: u32| menu::spot(&layout, (x.into(), y.into()));
    let alone = menu_layout(&window_menu(), scene.size, cell, 1.);
    assert_eq!(menu.panel, alone.panel);
    let (a, b) = (chart.panel, settings.panel);
    assert!(a.x < b.x + b.width && b.x < a.x + a.width);
    assert!(a.y < b.y + b.height && b.y < a.y + a.height);
    // The two under it are dimmed and still there: the heading of the settings, a row of the
    // menu, and the menu's row that led on, marked without the ring.
    let under = letter(settings.title[0]);
    assert_eq!(spot(under.0, under.1), Some(menu::Spot::Panel(1)));
    assert_eq!(at(under.0, under.1), DIM);
    let row = menu.rows[0];
    let other = (row.x + cell.width + cell.width / 2, row.y + row.height / 2);
    assert_eq!(spot(other.0, other.1), Some(menu::Spot::Row(2, 0)));
    assert_eq!(at(other.0, other.1), DIM);
    let led = menu.focus;
    assert!(matches!(
        spot(led.x + 1, led.y + 1),
        Some(menu::Spot::Row(2, _))
    ));
    assert_eq!(at(led.x + 1, led.y + 1), FOCUS);
    assert_eq!(at(led.x, led.y), FOCUS);
    // Beside them all the tab is as it is.
    let beside = (menu.panel.x / 2, scene.size.1 - 2 * cell.height);
    assert_eq!(spot(beside.0, beside.1), None);
    assert_eq!(at(beside.0, beside.1), GROUND);
    pending_reference(&gpu, "popup-sheet", scene.size, &pixels);
}

/// A shell's text as a tab shows it, for the pictures.
fn shell_text(cols: usize, rows: usize) -> Term {
    let mut grid = term(cols, rows);
    let green = "\x1b[38;2;117;222;175m";
    let blue = "\x1b[38;2;120;170;230m";
    let plain = "\x1b[0m";
    let lines = [
        format!("{green}guest@harbour{plain}:{blue}~/work/notes{plain}$ ls -l"),
        "total 48".into(),
        "-rw-r--r-- 1 guest guest  1830 Mar  3 09:12 README.md".into(),
        format!("drwxr-xr-x 4 guest guest  4096 Mar  3 09:10 {blue}drafts{plain}"),
        format!("drwxr-xr-x 2 guest guest  4096 Feb 27 17:44 {blue}figures{plain}"),
        "-rw-r--r-- 1 guest guest 12044 Mar  2 21:05 journal.txt".into(),
        "-rw-r--r-- 1 guest guest   512 Feb 20 08:31 todo.txt".into(),
        format!(
            "{green}guest@harbour{plain}:{blue}~/work/notes{plain}$ wc -l journal.txt todo.txt"
        ),
        "  318 journal.txt".into(),
        "   21 todo.txt".into(),
        "  339 total".into(),
        format!(
            "{green}guest@harbour{plain}:{blue}~/work/notes{plain}$ grep -n harbour journal.txt"
        ),
        "12:the harbour was quiet, and the boats lay on each other like sheets of paper".into(),
        "87:from the harbour wall one sees the whole chain of lights".into(),
        "203:a second look at the harbour, in the evening".into(),
        format!("{green}guest@harbour{plain}:{blue}~/work/notes{plain}$ ping -c 3 localhost"),
        "PING localhost (127.0.0.1) 56(84) bytes of data.".into(),
        "64 bytes from localhost (127.0.0.1): icmp_seq=1 ttl=64 time=0.031 ms".into(),
        "64 bytes from localhost (127.0.0.1): icmp_seq=2 ttl=64 time=0.044 ms".into(),
        "64 bytes from localhost (127.0.0.1): icmp_seq=3 ttl=64 time=0.040 ms".into(),
        format!("{green}guest@harbour{plain}:{blue}~/work/notes{plain}$ "),
    ];
    for (row, line) in lines.iter().enumerate().take(rows) {
        advance_at(&mut grid, row, line);
    }
    grid
}

/// Pictures to look at, with the system's letters: `XIU_DRAW_PICTURES` names the folder they are
/// written to. Without it nothing is drawn. They are no references: fonts differ by computer.
#[test]
fn pictures_of_the_pop_ups_for_looking_at() {
    use xiu_core::menu::preferences::Preferences;
    use xiu_core::shell::{Shell, ShellInfo};

    let Some(folder) = std::env::var_os("XIU_DRAW_PICTURES") else {
        return;
    };
    let Some(gpu) = headless_device() else { return };
    let scale = 2.;
    let grid = shell_text(96, 30);
    let shell = Shell::new(ShellInfo {
        version: String::new(),
        renderer: String::new(),
        adapter: String::new(),
        account: String::new(),
    });
    let prefs = Preferences::new(&shell);
    let chain = two_submenus("Help");
    let on_menu = settings_on_the_menu(&prefs.menu);
    let chart = chart_on(on_menu.clone());
    for (menu, name) in [
        (&chain, "menu-200"),
        (&prefs.menu, "preferences-200"),
        (&on_menu, "settings-on-menu-200"),
        (&chart, "keyboard-200"),
    ] {
        for high_contrast in [false, true] {
            let cache =
                xiu_glyphs::GlyphCache::new(&gpu.device, &gpu.queue, 5 * 512 * 512).unwrap();
            let mut scene = TestConsole::with_glyphs(
                &gpu,
                &grid,
                scale,
                cache,
                Box::new(crate::fonts::system_glyphs(scale)),
                Default::default(),
            );
            scene.painter.high_contrast = high_contrast;
            let layout = menu_layout(menu, scene.size, scene.painter.cell(), scale);
            scene.full_frame(
                &gpu,
                &grid,
                Widgets {
                    menu: Some((menu, &layout)),
                    ..Default::default()
                },
            );
            let pixels = scene.pixels(&gpu, false);
            let suffix = if high_contrast { "-high-contrast" } else { "" };
            let path = std::path::Path::new(&folder).join(format!("{name}{suffix}.png"));
            super::compare::write(&path, scene.size, &pixels);
        }
    }
}
