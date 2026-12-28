//! liminal-xiu: Liminal Xiu, "Liminal 修". With no argument it opens its window, a text shell drawn
//! with Vulkan or else OpenGL; `--version` and `--help` print to the terminal it was started from
//! and end; `--snapshot FILE.png` draws the shell off-screen into a PNG.
//!
//! A release build on Windows is a GUI program: no console window opens with it, and it prints
//! through the console of the terminal it was started from (`console.rs`).

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod input;
mod keyboard;
mod keyboard_page;
mod schemes;

mod account;
mod classic;
mod console;
mod monitors;
mod notice;
mod os;
#[cfg(feature = "page")]
mod page;
mod perf;
mod recover;
mod snapshot;
mod tab;
mod window;

/// Whether this Xiu shows local pages.
const PAGES: bool = cfg!(feature = "page");
/// The exit code of a command line that cannot be read.
const EXIT_USAGE: i32 = 64;

fn main() {
    #[cfg(windows)]
    let dll_directories = xiu_pty::windows::default_dll_directories();

    use xiu_core::cli::{Command, help_text, parse, version_line};

    let init = |level| {
        init_log(level);
        #[cfg(windows)]
        log::info!("SetDefaultDllDirectories: {dll_directories}");
    };
    let version = xiu_command::VERSION;
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().is_some_and(|s| s == "perf") {
        console::attach_to_terminal();
        match perf::command(&args[1..]) {
            Ok(table) => console::say(&table),
            Err(e) => {
                console::complain(&format!("liminal-xiu: {e}"));
                std::process::exit(1)
            }
        }
        return;
    }
    if classic::asked(&args) {
        console::attach_to_terminal();
        std::process::exit(classic::run(classic::Why::Asked));
    }
    let command = parse(args, PAGES);
    let trace = perf::path();
    if trace.is_some()
        && let Err(error) = xiu_perf::start()
    {
        console::complain(&format!("liminal-xiu: {error}"));
        std::process::exit(1);
    }
    if !matches!(command, Ok(Command::Window { .. })) {
        // what is printed reaches the terminal Xiu was started from
        console::attach_to_terminal();
    }
    let code = match command {
        Ok(Command::Version) => {
            console::say(&version_line(version));
            0
        }
        Ok(Command::Help) => {
            console::say(&help_text(version, PAGES));
            console::say(perf::HELP);
            0
        }
        Ok(Command::Snapshot(args)) => {
            // quiet: what went wrong, not the Vulkan loader's notes on this machine's layers
            // the snapshot's own time (xiu_core::timed, at info) shown among the warnings
            init("warn,wgpu_hal::vulkan::instance=error,xiu_core::timed=info");
            snapshot::run(&args)
        }
        Ok(Command::Window { animation, page }) => {
            init("info");
            use std::io::IsTerminal;
            classic::fallback(
                window::run(animation, page),
                console::attach_to_terminal,
                || std::io::stdout().is_terminal(),
                || xiu_draw::find_adapter().map(|_| ()),
                classic::run,
            )
            .unwrap_or_else(window::StartupError::report)
        }
        Err(why) => {
            console::complain(&format!("liminal-xiu: {why}"));
            EXIT_USAGE
        }
    };
    if let Some(path) = trace {
        console::attach_to_terminal();
        match xiu_perf::finish(&path, "native") {
            Ok(table) => console::say(&table),
            Err(e) => {
                console::complain(&format!("liminal-xiu: trace: {e}"));
                std::process::exit(1)
            }
        }
    }
    if code != 0 {
        std::process::exit(code);
    }
}

/// Logs to standard error at `level` unless RUST_LOG says otherwise, each line in the logs' form:
/// `2001-02-03T00:49:16.123456-08:00 [pid 1234 xiu] INFO target: message` (xiu_core::stamp).
fn init_log(level: &str) {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or(level))
        .format(|buf, record| xiu_core::stamp::write_record(buf, "xiu", record))
        .init();
}

/// window.rs needs a window, and no test opens one: how it acts on the pointer's actions
/// (`xiu_core::controls`) is pinned here by its source. The window has no OS decorations and is
/// never smaller than the symbols need; each action does what its symbol says (the triangle
/// minimises, the square maximises or restores, the X closes the way the OS's close request goes).
#[cfg(test)]
mod controls_source {
    const WINDOW: &str = include_str!("window.rs");

    #[test]
    fn session_end_hooks_use_the_bounded_planner_and_restore_the_window_procedure() {
        let window = flat(&code(WINDOW)).replace(' ', "");
        let os = flat(&code(include_str!("os.rs"))).replace(' ', "");
        let open = window
            .split_once("fnopen(")
            .unwrap()
            .1
            .split_once("self.window=Some(window)")
            .unwrap()
            .0;
        for pin in [
            "os::EndSubclass::install(",
            "Shutdown::start(",
            "Budget::Windows",
            "complete.store(true,",
            "wakes.send(UserEvent::EndSession)",
        ] {
            assert!(open.contains(pin), "missing {pin}");
        }
        let close = window.split_once("fnfinish_close(").unwrap().1;
        assert!(
            close.find("self.end_subclass.take()").unwrap()
                < close.find("self.window=None").unwrap()
        );
        assert!(window.contains("UserEvent::EndSession=>{"));
        assert!(window.contains("os::sigterm::install(events.clone())"));
        assert!(os.contains("SetWindowSubclass(handle,Some(procedure),1,0)"));
        assert!(os.contains("EndMsg::Forward=>unsafe{DefSubclassProc(window,msg,wparam,lparam)}"));
        assert!(os.contains("implDropforEndSubclass{fndrop(&mutself){ifletSome(window)=hwnd(&self.0){unsafe{RemoveWindowSubclass(window,Some(procedure),1)};"));
        let handler = os
            .split_once("fnon_term(_:libc::c_int){")
            .unwrap()
            .1
            .split_once("fnpipe()")
            .unwrap()
            .0;
        assert_eq!(
            handler,
            "RECEIVED.store(true,Ordering::Release);unsafe{libc::write(WRITE.load(Ordering::Relaxed),[1_u8].as_ptr().cast(),1)};}"
        );
    }

    /// No test closes a window. Every way to close it goes through `ask_close`: there quitting comes before any
    /// question, takes the window off the screen before the slow part of its end, and leaves the event loop running
    /// until the tabs have ended.
    #[test]
    fn quitting_hides_the_window_first_and_the_loop_waits_for_the_tabs() {
        let window = flat(&code(WINDOW)).replace(' ', "");
        for pinned in [
            "fnclose(&mutself,event_loop:&ActiveEventLoop){self.ask_close(event_loop,CloseTarget::Window);}",
            "{ifself.quits(target){self.quit(event_loop);}elseifself.request_next_close(target){",
            "ifletSome(plan)=&mutself.shutdown{matchplan.tick(self.started.elapsed()){Some(at)=>",
            "None=>{self.closing=Self::limit_exit(EXIT_LIMIT);self.leave_screen();event_loop.exit();}",
            // On Windows the window stays, hidden: it hears a sign-out, and the driver goes after the tabs.
            "#[cfg(not(windows))]self.leave_screen();event_loop.set_control_flow(ControlFlow::Poll);",
            "shell.set_asks_to_quit(self.store.load_ask_quit().map_or_else(",
        ] {
            assert!(window.contains(pinned), "window.rs: {pinned}");
        }
        let quit = window.split_once("fnquit(").unwrap().1;
        let quit = quit.split_once("fnfinish_close(").unwrap().0;
        let hidden = quit.find("window.set_visible(false);").unwrap();
        // A tab that never answers cannot keep the hidden Xiu running for ever.
        let limited = quit
            .find("self.closing=Self::limit_exit(QUIT_LIMIT);")
            .unwrap();
        assert!(hidden < limited && limited < quit.find("self.leave_screen();").unwrap());
        for once in ["self.closing=", "self.leave_screen();"] {
            assert_eq!(quit.matches(once).count(), 1, "{once}");
        }
        assert!(!quit.contains("event_loop.exit()"));
    }

    /// The source with its line breaks and indentation folded to single spaces.
    fn flat(source: &str) -> String {
        source.split_whitespace().collect::<Vec<_>>().join(" ")
    }

    /// The source without its line comments (a `//` outside a string to the line's end), so a
    /// comment reworded does not fail a pin.
    fn code(source: &str) -> String {
        source
            .lines()
            .map(|line| {
                let cut = line
                    .match_indices("//")
                    .map(|(i, _)| i)
                    .find(|i| line[..*i].matches('"').count() % 2 == 0);
                cut.map_or(line, |i| &line[..i])
            })
            .collect::<Vec<_>>()
            .join(
                "
",
            )
    }

    #[test]
    fn a_comment_is_not_code() {
        assert_eq!(
            code(
                "let a = 1; // one
// two
let b = \"//\"; // three"
            ),
            "let a = 1; 

let b = \"//\"; "
        );
    }

    #[test]
    fn the_window_is_undecorated_and_each_action_does_what_its_symbol_says() {
        let w = flat(&code(WINDOW));
        for pinned in [
            ".with_decorations(false) .with_min_inner_size(LogicalSize::new(min_w, min_h));",
            "Action::ToggleOverlay => self.toggle_overlay(event_loop),",
            // the key of a symbol goes the way of a click on it
            "TabKey::Control(symbol) => { self.act(event_loop, ring::pressed(symbol)); self.follow_overlay(); }",
            "Action::Menu => { self.open_menu(); self.follow_overlay(); window.request_redraw(); }",
            // the triangle, the square and the X
            "Action::Minimise => { log::info!(\"minimising\"); if let Some(renderer) = &mut self.renderer { renderer.pause_scheme(); } window.set_minimized(true); }",
            "Action::MaximiseRestore => { let maximised = os::is_maximised(&window);",
            "window.set_maximized(!maximised);",
            "Action::Close => { log::info!(\"the X: closing\"); self.close(event_loop); }",
            "WindowEvent::CloseRequested => { log::debug!(\"close requested\"); self.close(event_loop); }",
            "Action::Drag => { if let Err(e) = window.drag_window() {",
            "Action::Resize(edge) => { if let Err(e) = window.drag_resize_window(direction(edge)) {",
            "let outcome = renderer.render(&view, None, self.pointer.chrome(overlay));",
            "self.pointer.set_restore(os::is_maximised(&window)); self.update_pointer_icon();",
            // the frames drawn with the pointer's chrome, which carries the hover, and a pointer
            // outcome that changes it draws a frame
            "let chrome = self .pointer .chrome(self.shell.as_ref().is_none_or(Shell::overlay));",
            "self.update_pointer_icon(); if outcome.redraw { self.misses.rearm(); window.request_redraw(); }",
            "pointer: Pointer::new(Layout::default(), os::double_click()),",
            "if !decorated { return Frame::default(); }",
            // the window has its icon before it is seen, and on Windows another one on a screen of another scale
            "self.cloaked = os::set_cloaked(&window, true); os::window_icon::show(&window, window.scale_factor());",
            "if let Some(window) = &self.window { #[cfg(windows)] os::window_icon::show(window, scale_factor);",
            // two presses on the strip are compared on the screen: the window's place at open and
            // at each move reaches the pointer
            "} if let Ok(at) = window.outer_position() { let _ = self.pointer.window_at(f64::from(at.x), f64::from(at.y)); } self.tracker",
            "WindowEvent::Moved(pos) => { log::debug!(\"moved to {},{}\", pos.x, pos.y); self.observe(); self.tell_refresh(); let _ = pointer(&mut self.pointer, &event, 0.0); }",
        ] {
            assert!(w.contains(pinned), "window.rs: {pinned}");
        }
        // the caption buttons' state and the symbols' lit state are gone
        for never in [
            "ToggleControls",
            "ToggleSquare",
            "ToggleCross",
            "pointer.controls()",
            "pointer.square()",
            "pointer.cross()",
        ] {
            assert!(!w.contains(never), "window.rs: {never}");
        }
    }

    #[test]
    fn the_window_tells_the_schemes_its_monitors_refresh() {
        // winit's rate of the monitor the window is on, at the open (once the window is kept), at
        // the reveal, and after a move, a resize, a change of scale or the window seen again
        // (another monitor, maybe); while the monitor names none (a Wayland surface before it is
        // mapped), the next drawn frames ask again; said again only when it changed
        let w = flat(&code(WINDOW));
        for pinned in [
            "let rate = window .current_monitor() .and_then(|m| m.refresh_rate_millihertz());",
            "if !self.refresh.heard(rate) { return; } if let Some(renderer) = &mut self.renderer { renderer.scheme_refresh(self.refresh.seconds()); }",
            "fn tell_refresh(&mut self) { self.refresh.rearm(); self.ask_refresh(); }",
            "self.window = Some(window); self.tell_refresh(); self.try_first_frame(event_loop);",
            "self.revealed = true; event_loop.set_control_flow(ControlFlow::Wait); window.request_redraw(); self.tell_refresh(); self.sync_surfaces(); }",
            "renderer.present_prepared(prepared, animation, chrome, widgets)",
            "renderer.render_with_widgets(&view, animation, chrome, widgets)",
            "(outcome, view.cursor, None)",
            "if self.refresh.after_frame() { self.ask_refresh(); }",
            // a tab whose own background covers the scheme lets it wait
            "animation = animation.filter(|_| !covers_scheme);",
            "self.observe(); self.tell_refresh(); self.misses.rearm(); if self.revealed {",
            "self.observe(); self.tell_refresh(); let _ = pointer(&mut self.pointer, &event, 0.0);",
            "log::debug!(\"scale factor now {scale_factor}\"); self.tell_refresh();",
            "self.occluded = occluded; if !occluded { self.tell_refresh(); }",
            "refresh: crate::schemes::RefreshAsk::default(),",
        ] {
            assert!(w.contains(pinned), "window.rs: {pinned}");
        }
    }

    #[test]
    fn a_failed_frame_loop_or_exit_goes_through_its_recovery() {
        // No window in tests: recover.rs and window.rs test the parts, this pins where they act.
        let w = flat(&code(WINDOW)).replace(' ', "");
        assert_eq!(w.matches("self.draw_or_recover(event_loop);").count(), 2);
        assert_eq!(w.matches("self.draw()").count(), 1);
        // so does the one that the frames a second need for themselves
        let frames = flat(&code(include_str!("window/frames.rs"))).replace(' ', "");
        assert_eq!(
            frames.matches("self.draw_or_recover(event_loop);").count(),
            1
        );
        assert_eq!(frames.matches("self.draw()").count(), 0);
        // the first frame goes the way of all others, and nothing else draws
        assert_eq!(w.matches("self.first_frame(event_loop)").count(), 1);
        for pinned in [
            "letdrawn=guarded(||self.draw());self.recover_fault(event_loop,drawn.err());",
            "letdrawn=guarded(||self.first_frame(event_loop));self.recover_fault(event_loop,drawn.err());",
            "ifletSome((why,fault))=self.drawing_fault(panic){self.recover_drawing(event_loop,why,Some(fault));}",
            "self.device_lost=renderer.lost();ifself.device_lost||renderer.errors().any(){return;}matchself.first.after(",
            "renderer.set_tube(tube);ifrenderer.errors().any(){return;}",
            "without_error(&renderer.errors().clone(),renderer.prepare_term(term,look,extras),),",
            "self.graphics=Some(renderer.errors().clone());self.trace.backend=Some(renderer.backend());",
            "xiu.trace.folder=xiu_core::profile_store::profiles_folder(",
            "FirstStep::GiveUp=>{self.trace.keep(Fault::here(Kind::NotPresented));",
            "Next::Renew=>self.surface_lost=true,",
            "self.recover_fault(event_loop,None);ifself.rebuild.take_due(",
            // a window that was never shown gets no event that would start the renderer again
            "if!self.revealed&&letSome(due)=self.rebuild.due(){event_loop.set_control_flow(ControlFlow::WaitUntil(self.started+due));}",
            "on_renderer(renderer,&mutself.renderer_fault,|renderer|{letmoved=",
            "on_renderer(renderer,&mutself.renderer_fault,|r|{r.resize((now.width,now.height));});",
            "on_renderer(renderer,&mutself.renderer_fault,|r|{r.set_scale(scale_factor);});",
            "renderer.set_scheme(name);",
            "ifself.rebuild.take_due(self.started.elapsed()){self.rebuild_renderer(event_loop);}",
            "self.motion.wheel_idle,rebuild]",
            "matchguarded(||event_loop.run_app(&mutxiu)){",
            "Err(fault)=>{lettext=xiu.crashed(fault);",
            "self.closing=Self::limit_exit(EXIT_LIMIT);",
        ] {
            assert!(w.contains(pinned), "window.rs: {pinned}");
        }
        let classic = flat(&code(include_str!("classic.rs")));
        assert!(classic.contains(
            "let _limit = Watchdog::start(host::end_requested, EXIT_LIMIT, force_exit);"
        ));
    }

    #[test]
    fn the_tab_prepares_under_its_lock_and_presents_the_owned_frame_after_unlock() {
        let w = flat(&code(WINDOW));
        let (locked, unlocked) = w
            .split_once("let frame = tab.state.with(|s| {")
            .unwrap()
            .1
            .split_once("}); if let Some(hold)")
            .unwrap();
        assert!(locked.contains("let prepared = prepare(renderer, &s.term, look, &extras);"));
        assert!(!locked.contains("present(renderer"));
        assert!(unlocked.contains("let outcome = present(renderer, prepared, self);"));
        let draw = w.split_once("fn draw(&mut self) {").unwrap().1;
        let after_prepare = draw
            .split_once("renderer.prepare_term(term, look, extras)")
            .unwrap()
            .1;
        assert!(draw.contains("let view = PresentedTab::new(look.identity, term, extras);"));
        assert!(
            after_prepare.contains("|renderer, (prepared, cursor, view, covers_scheme), surfaces|")
        );
        assert!(after_prepare.contains("self.scene_frame_done(outcome, tab_view);"));
        assert!(
            after_prepare
                .contains("renderer.present_prepared(prepared, animation, chrome, widgets)")
        );
    }

    #[test]
    fn grid_changes_reach_only_the_presented_ime_and_hits() {
        // No window in tests. Pin just the event and renderer boundaries here.
        let w = flat(&code(WINDOW)).replace(' ', "");
        assert!(w.contains(
            "TabKey::Font(key)=>{self.surfaces.zoom(key);self.after(event_loop,Effect::Redraw);"
        ));
        assert!(w.contains("self.sync_console();self.transfer_owner();"));
        assert!(
            w.contains("self.shell=Some(shell);self.restore_opacity();self.restore_profiles();")
        );
        assert!(w.contains("xiu.profiles=ProfileStore::of_account(|k|std::env::var_os(k));"));
        assert!(w.contains("ifoutcome==FrameOutcome::Presented{self.place_ime(cursor);}"));
        assert!(w.contains(
            "scene_input::ime_area(self.html_caret().or(renderer.field_caret()),renderer.last_presented(),cursor,)"
        ));
        assert!(w.contains("leteffect=self.ime_input(now,event);"));
        assert!(w.contains("letconsole=self.surfaces.console().unwrap_or(&default);"));
        assert!(w.contains(
            "changed=renderer.set_console(console)||moved;});ifchanged{self.reflow(self.size());"
        ));
        assert!(w.contains(".is_some_and(|shell|renderer.set_row_at(shell.row_at()));"));
        // A window that opens, and one whose graphics device was lost, have the row where it was kept.
        assert!(w.contains("shell.set_row_at(self.store.load_tabs().map_or_else("));
        assert_eq!(w.matches("renderer.set_row_at(shell.row_at());").count(), 2);
        assert!(w.contains("is_synthetic:false,..}ifself.focused=>"));
        assert!(w.contains("matchself.pointer_event(&event,now,self.renderer.as_ref().and_then(Renderer::last_presented),){"));
        assert!(w.contains(
            "=presented{self.keyboard.pointer(nowasu64,event,grid.cell,grid.margins,shell);"
        ));
    }

    #[test]
    fn the_native_window_receives_tab_wakes_and_releases_keys_on_focus_loss() {
        let w = flat(&code(WINDOW));
        let glue = flat(&code(include_str!("commands.rs")));
        assert!(w.contains("UserEvent::EndSession => {"));
        assert!(w.contains("other => commands::event(self, event_loop, other)"));
        assert!(glue.contains("UserEvent::PtyOutput { tab } | UserEvent::ChildExited { tab, .. } => { if let Some(target) = xiu.tab_wake(tab)"));
        assert!(w.contains("WindowEvent::Focused(false) => { self.focus_lost();"));
        let wheel = w
            .split_once("WindowEvent::MouseWheel { delta, phase, .. } => {")
            .unwrap()
            .1;
        assert!(wheel.contains("if self.tab_visible() { self.tab_wheel(delta); self.after(event_loop, Effect::Redraw); return; }"));
    }

    #[test]
    fn command_server_follows_the_window() {
        let w = flat(&code(WINDOW));
        let glue = flat(&code(include_str!("commands.rs")));
        assert!(w.contains("commands::resume(self, event_loop)"));
        assert!(w.contains("commands::sync(self)"));
        assert!(w.contains("commands::key("));
        assert!(w.contains("fn exiting(&mut self, _: &ActiveEventLoop) { commands::stop();"));
        // a tab that starts while the window opens is told where the window answers
        let (_, resume) = glue.split_once("fn resume(").unwrap();
        let (serving, opening) = resume.split_once("xiu.open(event_loop);").unwrap();
        assert!(serving.contains("Server::start("));
        assert!(serving.contains("window_starts(HOST.with_borrow("));
        assert!(
            opening
                .trim_start()
                .starts_with("if xiu.window.is_none() || xiu.exit_code != 0 { stop(); }")
        );
        assert!(glue.contains("drop(host.take())); crate::tab::window_stops();"));
        assert!(glue.contains("window.set_title("));
        assert!(glue.contains("UserEvent::Command { ticket } =>"));
    }

    #[test]
    fn the_dll_search_is_set_before_the_first_startup_operation() {
        let src = flat(&code(include_str!("main.rs")));
        let main = src.split_once("fn main() {").unwrap().1;
        assert!(main.starts_with(
            " #[cfg(windows)] let dll_directories = xiu_pty::windows::default_dll_directories();"
        ));
        assert!(main.contains("init_log(level); #[cfg(windows)] log::info!(\"SetDefaultDllDirectories: {dll_directories}\");"));
    }

    #[test]
    fn the_windows_system_menu_assumptions_match_this_winit() {
        assert!(
            flat(include_str!("../../../Cargo.lock"))
                .contains("name = \"winit\" version = \"0.30.13\"")
        );
        for source in [WINDOW, include_str!("os.rs")] {
            let code = code(source);
            for api in ["with_menu(", "SetMenu(", "CreateMenu("] {
                assert!(
                    !code.contains(api),
                    "recheck F10 and Alt before attaching a menu"
                );
            }
        }
    }
}
