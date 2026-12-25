//! Native command host. The event loop owns one Xiu on its UI thread. Workers
//! only see a ticket queue and wake sender, never a Window, Shell or keyboard.
use std::cell::RefCell;
use std::sync::LazyLock;

use super::{ActiveEventLoop, Effect, Front, Keyboard, ROOT, Shell, UserEvent, Xiu, change_title};
#[path = "command_server/mod.rs"]
mod command_server;
use command_server::{Dispatcher, Server};
use xiu_command::LocalRegistry;
use xiu_core::shell::{Key, register_keyboard};
use xiu_core::title::tab_window_title;

type Editor = fn(&mut Keyboard, &mut Shell, Key, u64) -> Effect;

fn keyboard() -> &'static LocalRegistry<Editor> {
    static LOCAL: LazyLock<LocalRegistry<Editor>> = LazyLock::new(|| {
        let mut registry = LocalRegistry::default();
        register_keyboard(&mut registry, Keyboard::editor as Editor);
        registry
    });
    &LOCAL
}

pub(super) fn key(kb: &mut Keyboard, shell: &mut Shell, key: Key, now: u64) -> Effect {
    if key == Key::Enter {
        let words: Vec<_> = shell
            .input()
            .0
            .split_whitespace()
            .map(str::to_owned)
            .collect();
        if let Some((run, _)) = keyboard().lookup_handler(&words) {
            return run(kb, shell, key, now);
        }
    }
    // Preserve layout, notices, paste and menu handling for ordinary editor input.
    kb.editor(shell, key, now)
}

#[derive(Default)]
struct Host {
    server: Option<Server>,
    dispatch: Option<Dispatcher>,
    root_title: Option<String>,
}

// Xiu currently has one window per native event loop. Keep the companion on
// that thread. The exiting callback drops all workers before the window goes.
thread_local! {
    static HOST: RefCell<Host> = RefCell::default();
}

pub(super) fn stop() {
    HOST.with(|host| drop(host.take()));
    crate::tab::window_stops();
}

/// The title that a command gave Root.
pub(super) fn root_title() -> Option<String> {
    HOST.with_borrow(|host| host.root_title.clone())
}

pub(super) fn native_shell(info: xiu_core::shell::ShellInfo) -> Shell {
    Shell::new(info)
}

pub(super) fn resume(xiu: &mut Xiu, event_loop: &ActiveEventLoop) {
    if xiu.window.is_some() || xiu.exit_code != 0 {
        return;
    }
    // The first tab can start while the window opens, and is told where the window answers.
    let events = xiu.events.clone();
    let dispatch = Dispatcher::new(move |_, ticket| events.send(UserEvent::Command { ticket }));
    HOST.with_borrow_mut(|host| match Server::start(dispatch.clone()) {
        Ok(server) => {
            host.server = Some(server);
            host.dispatch = Some(dispatch);
        }
        Err(_) => log::warn!("command server unavailable"),
    });
    crate::tab::window_starts(HOST.with_borrow(|host| host.server.as_ref()?.address()));
    xiu.open(event_loop);
    if xiu.window.is_none() || xiu.exit_code != 0 {
        stop();
    }
}

pub(super) fn event(xiu: &mut Xiu, event_loop: &ActiveEventLoop, event: UserEvent) {
    match event {
        UserEvent::PtyOutput { tab } | UserEvent::ChildExited { tab, .. } => {
            if let Some(target) = xiu.tab_wake(tab) {
                xiu.closed_child(event_loop, tab, target);
            }
        }
        UserEvent::Command { ticket } => {
            let ids: Vec<_> = xiu.surfaces.tabs.order.iter().map(|s| s.id).collect();
            xiu.pause_questions(xiu.started.elapsed().as_millis() as u64);
            if let Some(shell) = &mut xiu.shell {
                xiu.surfaces.tabs.tell(shell);
            }
            if let Some(shell) = &mut xiu.shell
                && let Some(change) = HOST.with_borrow(|host| {
                    host.dispatch
                        .as_ref()
                        .and_then(|d| d.execute(ticket, shell, &ids))
                })
            {
                xiu.dispatch_tabs(false, &super::tabs::Launchers::native());
                xiu.after(event_loop, Effect::Redraw);
                sync_request(xiu, change.tab);
            } else if xiu.shell.as_ref().is_some_and(Shell::asks) {
                xiu.after(event_loop, Effect::Redraw);
            }
        }
        UserEvent::Access => xiu.access_event(event_loop),
        UserEvent::Wake => {
            if let Some(window) = &xiu.window {
                window.request_redraw();
            }
        }
        other => log::debug!("unhandled user event: {}", other.kind()),
    }
}

pub(super) fn sync(xiu: &mut Xiu) {
    xiu.look_for_programs(xiu_pty::offers::here);
    sync_request(xiu, None);
}

fn sync_request<P: Clone + Send + Sync + 'static>(xiu: &mut Xiu<P>, target: Option<u64>) {
    if let Some(on) = xiu.shell.as_mut().and_then(Shell::take_times) {
        xiu.set_times(on);
    }
    if let Some(scene) = xiu.shell.as_mut().and_then(Shell::take_scene_reset) {
        xiu.reset_scene(scene);
    }
    let target = target.unwrap_or_else(|| xiu.surfaces.active_id());
    if let Some(title) = xiu.shell.as_mut().and_then(Shell::take_title) {
        let title = xiu_term::clean_title(&title);
        if target == ROOT {
            HOST.with_borrow_mut(|host| host.root_title = Some(title));
        } else if let Some(slot) = xiu.surfaces.tabs.by_id_mut(target) {
            slot.set_title(title);
            xiu.update_title();
        }
        // The frame for the key that gave the command may be drawn already, with the title before.
        xiu.redraw_scene();
    }
    let root = xiu.surfaces.front == Front::Root && !xiu.html_visible();
    let Some(window) = &xiu.window else { return };
    HOST.with_borrow(|host| {
        if root && let Some(title) = &host.root_title {
            change_title(
                &mut xiu.last_title,
                tab_window_title(Some(title), ""),
                |title| window.set_title(title),
            );
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use xiu_core::shell::{ShellInfo, help_lines};

    fn root_shell() -> Shell {
        let mut shell = Shell::new(ShellInfo {
            version: "1".into(),
            renderer: "gpu".into(),
            adapter: String::new(),
            account: "owner".into(),
        });
        shell.set_overlay(true);
        shell
    }

    #[test]
    fn keyboard_registrations_use_the_real_editor_and_finish_help() {
        let mut kb = Keyboard::default();
        let mut shell = root_shell();
        let keyboard_lines: Vec<_> = keyboard()
            .help()
            .map(|h| xiu_command::format_help(&h))
            .collect();
        assert_eq!(keyboard_lines.len(), 2);
        assert!(help_lines().ends_with(&keyboard_lines));
        for line in ["keymap set german", "keyscan"] {
            key(&mut kb, &mut shell, Key::Text(line.into()), 0);
            assert_eq!(key(&mut kb, &mut shell, Key::Enter, 1), Effect::Redraw);
        }
        assert_eq!(kb.saved(), xiu_term::layout::Layout::German);
        assert!(kb.exclusive(2));
    }

    #[test]
    fn typed_times_is_explicit_and_consumed_once() {
        let mut xiu = crate::window::tests::ui(
            crate::tab::tests::Harness::new(xiu_pty::lifecycle::Kind::Linux).tab,
        );
        assert!(xiu.surfaces.times.is_none());
        for (line, expected) in [
            ("times on", true),
            ("times", true),
            ("times off x", true),
            ("times off", false),
            ("times yes", false),
        ] {
            let shell = xiu.shell.as_mut().unwrap();
            key(&mut xiu.keyboard, shell, Key::Text(line.into()), 0);
            key(&mut xiu.keyboard, shell, Key::Enter, 1);
            sync_request(&mut xiu, None);
            assert_eq!(xiu.surfaces.times.is_some(), expected, "{line}");
            assert_eq!(xiu.shell.as_mut().unwrap().take_times(), None);
        }
    }

    #[test]
    fn typed_scene_reset_clears_a_drag_once_on_the_owning_window() {
        use xiu_core::scene::{Chord, Input, Scene};
        use xiu_core::state::open_store;
        use xiu_core::wake::WakeSender;

        let mut xiu = Xiu::new(
            WakeSender::new((), |_, _| true),
            open_store(None),
            vec![],
            false,
        );
        let mut shell = root_shell();
        for event in [Input::LeftDown((30., 40.)), Input::Move((50., 70.))] {
            assert!(xiu.scene.input(event, Chord::Ctrl, false));
        }
        assert_ne!(xiu.scene, Scene::default());
        key(
            &mut xiu.keyboard,
            &mut shell,
            Key::Text("scene reset".into()),
            0,
        );
        assert_eq!(
            key(&mut xiu.keyboard, &mut shell, Key::Enter, 1),
            Effect::Redraw
        );
        xiu.shell = Some(shell);
        sync_request(&mut xiu, None);
        assert_eq!(xiu.scene, Scene::default());
        assert!(xiu.motion.refresh);
        assert!(xiu.scene.input(Input::Wheel(-1.), Chord::Ctrl, false));
        sync_request(&mut xiu, None);
        assert_ne!(xiu.scene, Scene::default());
    }

    #[test]
    fn a_requested_title_survives_reads_until_the_program_changes_it() {
        let h = crate::tab::tests::Harness::new(xiu_pty::lifecycle::Kind::Linux);
        let mut x = crate::window::tests::ui(h.tab);
        let request = |x: &mut Xiu<()>, id, name: &str| {
            use xiu_command::Context;
            x.shell.as_mut().unwrap().set_title(name);
            sync_request(x, Some(id));
        };
        request(&mut x, 1, "demo");
        x.tab_wake(1);
        assert_eq!(x.surfaces.tabs.current().unwrap().title(), "demo");
        x.select_id(ROOT);
        // The first line of the window has it at once: a frame is asked for.
        x.misses.after(xiu_core::frame::FrameOutcome::Missed(
            xiu_core::frame::Retry::Lost,
        ));
        assert_eq!(x.misses.in_a_row(), 1);
        request(&mut x, ROOT, "root");
        assert_eq!((x.misses.in_a_row(), x.front_title()), (0, "root".into()));
        request(&mut x, 1, "hidden");
        // The console is a terminal like a tab's, and its title is its own.
        request(&mut x, 0, "tools");
        assert_eq!(x.surfaces.tabs.console_info().title, "tools");
        assert_eq!(x.surfaces.tabs.summaries()[0].title, "hidden");
        x.select_id(1);
        assert_eq!(x.surfaces.tabs.current().unwrap().label().title, "hidden");
        x.surfaces
            .tabs
            .as_ref()
            .unwrap()
            .state
            .with(|s| s.term.advance(b"\x1b]2;new\x07"));
        x.tab_wake(1);
        assert_eq!(x.surfaces.tabs.current().unwrap().title(), "new");
        HOST.with_borrow(|h| assert_eq!(h.root_title.as_deref(), Some("root")));
        stop();
    }
}
