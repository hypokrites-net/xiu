//! The rule on real lines of /proc/PID/cgroup. "Seen" was read on Ubuntu 24.04 (systemd 255) in
//! WSL, the rest follows the documentation of the program named.

use xiu_command::session::{private_dir, private_socket, same_session};

const WINDOW: u32 = 5;
const CALLER: u32 = 35;

/// Where a program runs, its cgroup, and the login it belongs to. Programs of one login may
/// change each other's window. Without a login only a tab's programs may.
const PLACES: &[(&str, &str, Option<&str>)] = &[
    // systemd and GNOME
    (
        "GNOME, from the overview",
        r"0::/user.slice/user-1000.slice/user@1000.service/app.slice/app-gnome-liminal\x2dxiu-4242.scope",
        Some("desktop"),
    ),
    (
        "GNOME Terminal, a tab",
        "0::/user.slice/user-1000.slice/user@1000.service/app.slice/app-org.gnome.Terminal.slice/vte-spawn-0ec1b1b5-2dd5-4a4f-a7a5-7a8a5a9a5b11.scope",
        Some("desktop"),
    ),
    (
        "GNOME Shell",
        "0::/user.slice/user-1000.slice/user@1000.service/session.slice/org.gnome.Shell@wayland.service",
        Some("desktop"),
    ),
    (
        "the same with cgroup v1",
        "2:cpu:/\n1:name=systemd:/user.slice/user-1000.slice/user@1000.service/app.slice/gnome-terminal-server.service",
        Some("desktop"),
    ),
    // systemd and Plasma
    (
        "Plasma, from the menu",
        "0::/user.slice/user-1000.slice/user@1000.service/app.slice/app-liminal\\x2dxiu@0c5f6a3de0f24b7ba4d5b0a9e7c1f832.service",
        Some("desktop"),
    ),
    (
        "Konsole, a tab",
        "0::/user.slice/user-1000.slice/user@1000.service/app.slice/app-org.kde.konsole-2211.scope/tab(2230).scope",
        Some("desktop"),
    ),
    // seen: these cannot be told from a program of the desktop
    (
        "a service of the user",
        "0::/user.slice/user-1000.slice/user@1000.service/app.slice/run-u0.service",
        Some("desktop"),
    ),
    (
        "systemd-run --user --scope",
        "0::/user.slice/user-1000.slice/user@1000.service/app.slice/run-rf4afd517fec9497f908d0a0de446965a.scope",
        Some("desktop"),
    ),
    (
        "tmux, wherever it was started",
        "0::/user.slice/user-1000.slice/user@1000.service/app.slice/app-tmux.slice/tmux-spawn-9d4cf563-30c0-48b1-ba42-27c8b00c363d.scope",
        Some("desktop"),
    ),
    (
        "started by the user's dbus-daemon",
        "0::/user.slice/user-1000.slice/user@1000.service/session.slice/dbus.service",
        Some("desktop"),
    ),
    // seen
    (
        "a login on a terminal, so sway from a tty",
        "0::/user.slice/user-1000.slice/session-7.scope",
        Some("session 7"),
    ),
    (
        "a job of that login",
        "0::/user.slice/user-1000.slice/session-7.scope/job",
        Some("session 7"),
    ),
    (
        "SSH",
        "0::/user.slice/user-1000.slice/session-70.scope",
        Some("session 70"),
    ),
    (
        "a login without audit, cgroup v1",
        "2:cpu:/\n1:name=systemd:/user.slice/user-1000.slice/session-c9.scope\n0::/",
        Some("session c9"),
    ),
    // su and sudo keep the login of the one who typed them. Seen: root's login
    (
        "su or sudo to this user, from root's login",
        "0::/user.slice/user-0.slice/session-10.scope",
        None,
    ),
    // OpenRC with elogind
    ("elogind, a login", "0::/2", Some("elogind 2")),
    ("elogind, a program in it", "0::/2/job", Some("elogind 2")),
    (
        "elogind beside cgroup v1",
        "3:name=openrc:/dbus\n2:cpu:/\n1:name=elogind:/2\n0::/",
        Some("elogind 2"),
    ),
    ("elogind, another login", "0::/c2", Some("elogind c2")),
    ("OpenRC, sshd without elogind", "0::/openrc.sshd", None),
    // seen
    ("WSL with systemd", "0::/non-systemd", Some("WSL")),
    ("WSL's own processes", "0::/../..", None),
    (
        "a service of the machine",
        "0::/system.slice/cron.service",
        None,
    ),
    (
        "the user's service manager",
        "0::/user.slice/user-1000.slice/user@1000.service/init.scope",
        None,
    ),
    ("WSL or a container, no systemd", "0::/", None),
    ("Docker", "0::/system.slice/docker-3f4e9c0a7b52.scope", None),
    ("Docker without systemd", "0::/docker/3f4e9c0a7b52", None),
    (
        "rootless Docker",
        "0::/user.slice/user-1000.slice/user@1000.service/user.slice/docker-3f4e9c0a7b52.scope",
        None,
    ),
    (
        "rootless Podman",
        "0::/user.slice/user-1000.slice/user@1000.service/user.slice/libpod-3f4e9c0a7b52.scope/container",
        None,
    ),
    // another user
    (
        "another user's desktop",
        "0::/user.slice/user-1001.slice/user@1001.service/app.slice/run-u0.service",
        None,
    ),
    (
        "another user's login",
        "0::/user.slice/user-1001.slice/session-7.scope",
        None,
    ),
    // names that a user can give
    (
        "another manager below the user's slice",
        "0::/user.slice/user-1000.slice/user@1001.service/app.slice/run-u0.service",
        None,
    ),
    (
        "this manager below another user's slice",
        "0::/user.slice/user-1001.slice/user@1000.service/app.slice/run-u0.service",
        None,
    ),
    (
        "a login's name in a service",
        "0::/user.slice/user-1000.slice/user@1000.service/session-7.scope",
        None,
    ),
    (
        "not quite a login's name",
        "0::/user.slice/user-1000.slice/session-7.scope.bad",
        None,
    ),
    (
        "no login's name",
        "0::/user.slice/user-1000.slice/other-7.scope",
        None,
    ),
    (
        "below another root",
        "0::/x/user.slice/user-1000.slice/session-7.scope",
        None,
    ),
    (
        "other controllers",
        "2:cpu:/user.slice/user-1000.slice/session-7.scope\n1:cpu:/2",
        None,
    ),
    ("elogind's letter alone", "0::/c", None),
    ("below WSL's name", "0::/non-systemd/job", None),
    ("WSL's name further down", "0::/x/non-systemd", None),
    ("WSL's name, other controllers", "1:cpu:/non-systemd", None),
    ("not quite WSL's name", "0::/non-systemd2", None),
    ("nothing", "", None),
    ("no cgroup line", "bad", None),
];

fn shares(window: &str, caller: &str) -> bool {
    same_session(1000, WINDOW, CALLER, |pid, name| {
        let text = if pid == WINDOW { window } else { caller };
        (name == "cgroup").then(|| text.to_owned())
    })
}

#[test]
fn only_programs_of_one_login_share_a_window() {
    for (window, ours, a) in PLACES {
        for (caller, theirs, b) in PLACES {
            // a window in a systemd login also takes the desktop's programs, never the reverse
            let desktop = a.is_some_and(|a| a.starts_with("session ")) && *b == Some("desktop");
            assert_eq!(
                shares(ours, theirs),
                a.is_some() && a == b || desktop,
                "window: {window}, caller: {caller}"
            );
        }
    }
}

/// The caller's line, below a shell 15 that the window 5 has started in a tab.
fn from_tab(caller: &str, shell: &str, window: u32) -> bool {
    same_session(1000, window, CALLER, |pid, name| {
        let line = match (name, pid) {
            // a tab counts wherever its programs were moved to
            ("cgroup", 5) => "0::/system.slice/a.service",
            ("cgroup", _) => "0::/system.slice/b.service",
            ("stat", 35) => caller,
            ("stat", 25) => "25 (tmux: client) S 15 25 15 34816 25 4194304 0",
            ("stat", 15) => shell,
            ("stat", 5) => "5 (liminal-xiu) S 1 5 5 0 -1 4194304 0",
            _ => return None,
        };
        Some(line.to_owned())
    })
}

#[test]
fn a_program_of_a_tab_may_change_its_window() {
    let shell = "15 (zsh) S 5 15 15 34816 25 4194304 0";
    let caller = "35 (xiu) R 25 25 15 34816 25 4194304 0";
    assert!(from_tab(caller, shell, WINDOW));
    // in a session of its own, still below the shell
    assert!(from_tab("35 (xiu) R 25 35 35 0 -1 0 0", shell, WINDOW));
    // the program can call itself what it likes
    assert!(from_tab(
        "35 (a) S 1 1 1 () R 25 25 15 0 -1 0",
        shell,
        WINDOW
    ));
    assert!(!from_tab(
        "35 (x) S 5 35 35 (y) R 1 35 35 0 -1 0",
        shell,
        WINDOW
    ));
    // of another window, of none, and one whose line cannot be read
    assert!(!from_tab(caller, shell, 6));
    assert!(!from_tab("35 (xiu) R 1 25 15 34816 25 0 0", shell, WINDOW));
    assert!(!from_tab("35 (xiu) R", shell, WINDOW));
    // what the window starts beside its tabs leads no session
    assert!(!from_tab(caller, "15 (gio) S 5 5 5 0 -1 4194304 0", WINDOW));
    assert!(!from_tab(
        caller,
        "15 (gio) S 5 15 5 0 -1 4194304 0",
        WINDOW
    ));
    // parents that never end
    assert!(!from_tab("35 (xiu) R 35 35 35 0 -1 0 0", shell, WINDOW));
}

#[cfg(target_os = "linux")]
#[test]
fn the_files_of_a_process_are_read_from_proc() {
    use xiu_command::session::proc_file;
    let own = proc_file(std::process::id(), "stat").unwrap();
    assert!(own.starts_with(&format!("{} (", std::process::id())));
    assert_eq!(proc_file(0, "stat"), None);
}

#[test]
fn only_private_folders_and_sockets_of_the_same_user_are_accepted() {
    assert!(private_dir(7, 7, 0o40700, true));
    assert!(!private_dir(7, 8, 0o40700, true));
    assert!(!private_dir(7, 7, 0o40700, false));
    for mode in [0o770, 0o750, 0o755, 0o705, 0o600, 0o1700] {
        assert!(!private_dir(7, 7, mode, true));
    }
    assert!(private_socket(7, 7, 0o140600, true));
    assert!(private_socket(7, 7, 0o140755, true));
    assert!(!private_socket(7, 8, 0o140600, true));
    assert!(!private_socket(7, 7, 0o140620, true));
    assert!(!private_socket(7, 7, 0o140602, true));
    assert!(!private_socket(7, 7, 0o100600, false));
}
