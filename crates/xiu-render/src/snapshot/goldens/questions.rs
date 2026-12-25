use super::{TestConsole, advance_at, compare::pending_reference, headless_device, pixel, term};
use crate::Widgets;
use crate::paint::chrome::menu_layout;
use xiu_core::{menu::Action, question};

#[test]
fn a_surface_frame_draws_widgets_after_its_content_and_before_presenting() {
    let code = include_str!("../../lib.rs");
    let draw = code.split_once("    fn draw(").unwrap().1;
    let (frame, presented) = draw.split_once("self.queue.present(frame);").unwrap();
    assert!(!frame.contains("self.presented.update("));
    assert!(
        presented
            .trim_start()
            .starts_with("self.presented.update(&mut self.painter);")
    );
    let content = frame.split_once("self.painter.paint_widgets(").unwrap().0;
    assert!(content.contains("self.painter.paint_prepared("));
    assert!(content.contains("page.draw("));
}

#[test]
fn context_menu_anchors_at_the_press_below_find_and_above_link_preview() {
    use xiu_core::controls::menu_target;
    use xiu_core::menu::{Identity, Menu, MenuItem, Scope};

    let Some(gpu) = headless_device() else { return };
    let mut t = term(54, 17);
    t.advance(b"\x1b[?25l\x1b[4;20H\x1b]8;;file:///tmp/log\x07log\x1b]8;;\x07");
    let mut scene = TestConsole::new(&gpu, &t, 1., 5 * 512 * 512);
    let cell = scene.painter.cell();
    let (width, height) = scene.size;
    let mut widgets = Widgets {
        find: Some("Find 👩‍💻|  1/1  Alt+C case off"),
        ..Default::default()
    };
    // A search alone must be enough to run the chrome pass. Its first
    // character starts one cell beyond the Menu target in the title strip.
    scene.full_frame(&gpu, &t, widgets);
    let plain = scene.pixels(&gpu, false);
    let x = menu_target(1.).2 as u32 + cell.width;
    let y = (scene.painter.margins().top - cell.height) / 2;
    let ink = [240, 241, 244, 255];
    let focus = [30, 44, 66, 255];
    let panel = [28, 33, 42, 255];
    assert_eq!(pixel(&plain, width, x - 1, y), super::BLACK);
    assert_eq!(pixel(&plain, width, x, y), focus);
    let at = |dx| pixel(&plain, width, x + dx, y + cell.height / 2);
    assert_eq!(at(5), ink);
    assert_eq!(at(60), ink); // one two-column grapheme
    assert_eq!(at(75), ink); // caret
    assert_eq!(at(85), focus);

    let mut menu = Menu::new(
        Identity::Menu,
        vec![],
        vec![
            MenuItem::new("copy", "Copy", Scope::Tab, Action::Copy),
            MenuItem::new("reveal", "Reveal in folder", Scope::Tab, Action::RevealLink),
            MenuItem::new("clear", "Clear", Scope::Tab, Action::Clear),
        ],
        1,
    );
    menu.at = Some((198, 81));
    let layout = menu_layout(&menu, scene.size, cell, 1.);
    assert_eq!((layout.panel.x, layout.panel.y), (198, 81));
    widgets.menu = Some((&menu, &layout));
    widgets.status = Some("file:///tmp/log");
    scene.full_frame(&gpu, &t, widgets);
    assert_eq!(scene.painter.recorded.row_uploads, 0);
    let pixels = scene.pixels(&gpu, false);
    let probe = |x, y| pixel(&pixels, width, x, y);
    assert_eq!(probe(198, 81), panel);
    assert_eq!(probe(layout.focus.x, layout.focus.y), [120, 170, 230, 255]);
    assert_eq!(probe(x, y), focus);
    assert_eq!(probe(0, height - cell.height), panel);
    assert_eq!(probe(5, height - cell.height / 2), ink);
    pending_reference(&gpu, "context-find-preview", scene.size, &pixels);
}

#[test]
fn session_preferences_share_the_presented_profile_rows_and_focus() {
    use crate::{TabBars, TabLabel};
    use xiu_core::menu::{Identity, activate, hit, preferences::Preferences};
    use xiu_core::shell::{Shell, ShellInfo};

    let Some(gpu) = headless_device() else { return };
    let mut shell = Shell::new(ShellInfo {
        version: String::new(),
        renderer: String::new(),
        adapter: String::new(),
        account: String::new(),
    });
    for args in [
        &["new", "build"][..],
        &["set", "build", "folder", "work tree"],
        &["set", "build", "layout", "german"],
        &["set", "build", "scrollback", "800"],
        &["set", "build", "bell", "off"],
        &["set", "build", "default", "on"],
        &["set", "build", "startup", "build,default"],
    ] {
        shell
            .profile_command(&args.iter().map(|s| s.to_string()).collect::<Vec<_>>())
            .unwrap();
    }
    let mut prefs = Preferences::new(&shell);
    let menu = &prefs.menu;
    let mut scene = TestConsole::new(&gpu, &term(84, 40), 1., 5 * 512 * 512);
    scene.painter.set_tab_bars(true);
    let mut grid = term(84, 38);
    grid.advance(b"\x1b[?25l");
    let cell = scene.painter.cell();
    let layout = menu_layout(menu, scene.size, cell, 1.);
    let panel = layout.panel;
    assert!(matches!(menu.identity, Identity::Reserved(_)));
    assert_eq!(layout.title_text[0], "Sessions & Preferences");
    assert_eq!(layout.first_item, 0);
    assert_eq!(layout.rows.len(), menu.items.len());
    assert!(layout.row_text[0][0].starts_with("Profile"));
    assert!(layout.row_text[0][0].contains("build"));
    for setting in ["work tree", "800 rows", "build, default", "key scanner"] {
        assert!(
            layout
                .row_text
                .iter()
                .flatten()
                .any(|line| line.contains(setting))
        );
    }
    assert_eq!(layout.focus, layout.rows[0]);
    assert_eq!(panel.x, (scene.size.0 - panel.width) / 2);
    assert_eq!(panel.y, (scene.size.1 - panel.height) / 2);
    scene.full_frame(
        &gpu,
        &grid,
        Widgets {
            tabs: Some(TabBars {
                tabs: &[TabLabel {
                    id: 7,
                    title: "build",
                    url: "shell://",
                    state: "running",
                    place: crate::Place::Here,
                }],
                active: 7,
                message: None,
                focus: None,
                right: &[],
            }),
            menu: Some((menu, &layout)),
            ..Default::default()
        },
    );
    let pixels = scene.pixels(&gpu, false);
    let at = |x, y| pixel(&pixels, scene.size.0, x, y);
    let background = [28, 33, 42, 255];
    let focus = [30, 44, 66, 255];
    let ring = [120, 170, 230, 255];
    let ink = [240, 241, 244, 255];
    let title = layout.title[0];
    let y = title.y + title.height / 2;
    assert_eq!(at(panel.x, panel.y), background);
    assert_eq!(
        at(panel.x + cell.width + cell.width / 2, y),
        [255, 95, 87, 255]
    );
    assert_eq!(at(title.x + cell.width / 2, y), ink);
    assert_eq!(hit(&layout, (title.x.into(), y.into())), None);
    for (index, row) in layout.rows.iter().enumerate() {
        let y = row.y + row.height / 2;
        let x = row.x + cell.width + cell.width / 2;
        assert!(row.height >= 24);
        assert_eq!(hit(&layout, (x.into(), y.into())), Some(index));
        assert_eq!(hit(&layout, ((row.x + row.width).into(), y.into())), None);
        assert_eq!(at(row.x, y), if index == 0 { ring } else { background });
        if menu.items[index].enabled.is_ok() {
            assert_eq!(at(x, y), ink, "missing label for row {index}");
        }
    }
    pending_reference(&gpu, "session-preferences", scene.size, &pixels);

    let startup = menu
        .items
        .iter()
        .position(|item| item.id == "profile.startup")
        .unwrap();
    let action = activate(&mut prefs.menu, startup);
    prefs.answer(&mut shell, action, false);
    prefs.insert(",build");
    prefs.show_edit(68);
    let layout = menu_layout(&prefs.menu, scene.size, cell, 1.);
    assert_eq!(layout.title_text[0], "Startup tabs");
    let draft = "build,default,build";
    assert_eq!(layout.row_text[0][0], format!("{draft}|"));
    scene.full_frame(
        &gpu,
        &grid,
        Widgets {
            menu: Some((&prefs.menu, &layout)),
            ..Default::default()
        },
    );
    let pixels = scene.pixels(&gpu, false);
    let caret = layout.focus.x + (draft.len() as u32 + 1) * cell.width + cell.width / 2;
    let y = layout.focus.y + layout.focus.height / 2;
    assert_eq!(pixel(&pixels, scene.size.0, caret, y), ink);
    assert_eq!(pixel(&pixels, scene.size.0, caret + cell.width, y), focus);
    assert_eq!(hit(&layout, (caret.into(), y.into())), Some(0));
    pending_reference(&gpu, "session-startup", scene.size, &pixels);
}

#[test]
fn profile_font_preferences_present_each_setting_and_its_hit_row() {
    use xiu_core::menu::{activate, hit, preferences::Preferences};
    use xiu_core::shell::{Shell, ShellInfo};

    let Some(gpu) = headless_device() else { return };
    let mut shell = Shell::new(ShellInfo {
        version: String::new(),
        renderer: String::new(),
        adapter: String::new(),
        account: String::new(),
    });
    for (field, value) in [
        ("font", "Cascadia Mono"),
        ("size", "19"),
        ("line-height", "1.45"),
        ("letter-spacing", "2"),
        ("padding", "12"),
    ] {
        shell
            .profile_command(&["set", "default", field, value].map(String::from))
            .unwrap();
    }
    let mut prefs = Preferences::new(&shell);
    let action = activate(&mut prefs.menu, 0);
    prefs.answer(&mut shell, action, false);
    let menu = &mut prefs.menu;
    menu.focus = menu
        .items
        .iter()
        .position(|i| i.id == "profile.size")
        .unwrap();
    let mut grid = term(64, 24);
    grid.advance(b"\x1b[?25l");
    let mut scene = TestConsole::new(&gpu, &grid, 1., 5 * 512 * 512);
    let cell = scene.painter.cell();
    let layout = menu_layout(menu, scene.size, cell, 1.);
    assert_eq!(layout.title_text[0], "Font & size");
    assert_eq!(layout.rows.len(), 7);
    scene.full_frame(
        &gpu,
        &grid,
        Widgets {
            menu: Some((menu, &layout)),
            ..Default::default()
        },
    );
    let pixels = scene.pixels(&gpu, false);
    for (index, value) in [
        "default",
        "Cascadia Mono",
        "19 px",
        "145%",
        "2 px",
        "12 px",
        "Back",
    ]
    .into_iter()
    .enumerate()
    {
        let row = layout.rows[index];
        assert!(layout.row_text[index][0].contains(value));
        let y = row.y + row.height / 2;
        let x = row.x + cell.width + cell.width / 2;
        assert_eq!(hit(&layout, (x.into(), y.into())), Some(index));
        let bg = if index == 2 {
            [120, 170, 230, 255]
        } else {
            [28, 33, 42, 255]
        };
        assert_eq!(pixel(&pixels, scene.size.0, row.x, y), bg);
        assert_eq!(pixel(&pixels, scene.size.0, x, y), [240, 241, 244, 255]);
    }
    pending_reference(&gpu, "profile-font-preferences", scene.size, &pixels);
}

#[test]
fn close_question_covers_the_grid_and_marks_the_panel_in_red_italic() {
    let Some(gpu) = headless_device() else { return };
    let mut grid = term(38, 14);
    grid.advance(b"\x1b[?25l\x1b[48;2;17;94;66m");
    let line = " ".repeat(grid.cols());
    for row in 0..grid.rows() {
        advance_at(&mut grid, row, &line);
    }
    let mut scene = TestConsole::new(&gpu, &grid, 1., 5 * 512 * 512);
    let menu = question::close(
        "this tab runs vim",
        &[Action::InterruptAndClose, Action::CloseNow, Action::Cancel],
        Action::InterruptAndClose,
    );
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
    let probe = |x, y| pixel(&pixels, scene.size.0, x, y);
    let panel = layout.panel;
    // Around the panel its edge, and past the edge and the shadow the grid as it is.
    assert_eq!(probe(panel.x - 1, panel.y), [112, 122, 138, 255]);
    assert_eq!(probe(panel.x - 12, panel.y), [17, 94, 66, 255]);
    assert_eq!(probe(panel.x, panel.y), [28, 33, 42, 255]);
    assert_eq!(probe(layout.focus.x, layout.focus.y), [120, 170, 230, 255]);
    let mark_x = panel.x + cell.width;
    let mark_y = layout.title[0].y;
    assert_eq!(
        probe(mark_x + cell.width / 2, mark_y + cell.height / 2),
        [255, 95, 87, 255]
    );
    // StandIn encodes the italic face (2) in the second bit of row two.
    assert_eq!(probe(mark_x + 1, mark_y + 2), [28, 33, 42, 255]);
    assert_eq!(probe(mark_x + 2, mark_y + 2), [255, 95, 87, 255]);
    pending_reference(&gpu, "question-close", scene.size, &pixels);
}
