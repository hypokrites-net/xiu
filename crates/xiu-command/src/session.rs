//! Linux: who may change a window. The window and `xiu` both decide it here.
//! docs/USAGE.md says against whom. The kernel supplies the UIDs and process
//! IDs, /proc the rest. Neither the tab ID nor the folder proves a session.

/// For a caller that may only ask. Windows says the same.
pub const OTHER_SESSION: &str = "the Xiu window is in another login session, so it only answers \
    questions from here. Type the command in a tab of that window, or in a terminal on its desktop";

pub fn private_dir(uid: u32, owner: u32, mode: u32, is_dir: bool) -> bool {
    is_dir && owner == uid && mode & 0o7777 == 0o700
}

pub fn private_socket(uid: u32, owner: u32, mode: u32, is_socket: bool) -> bool {
    is_socket && owner == uid && mode & 0o022 == 0
}

/// `read` gives a file of a process, as [`proc_file`] does.
pub fn same_session(
    uid: u32,
    window: u32,
    caller: u32,
    read: impl Fn(u32, &str) -> Option<String>,
) -> bool {
    let shared = || {
        let (ours, theirs) = (read(window, "cgroup")?, read(caller, "cgroup")?);
        let (ours, theirs) = (login(&ours, uid)?, login(&theirs, uid)?);
        // Some desktops start in the login's scope and their terminals below user@UID.service.
        // Not the other way round: a caller in a scope can be another login, such as SSH.
        let desktop = theirs.starts_with("user@") && ours.starts_with("session-");
        Some(ours == theirs || desktop)
    };
    shared() == Some(true) || in_tab(caller, window, read)
}

pub fn proc_file(pid: u32, name: &str) -> Option<String> {
    let bytes = std::fs::read(format!("/proc/{pid}/{name}")).ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

/// The part of a cgroup path that all programs of one login share. Only its place in the path
/// counts: below `user@UID.service` the user may give a cgroup any name.
fn login(cgroup: &str, uid: u32) -> Option<&str> {
    let (slice, manager) = (format!("user-{uid}.slice"), format!("user@{uid}.service"));
    cgroup.lines().find_map(|line| {
        let (controller, path) = line.split_once(':')?.1.split_once(":/")?;
        let names: Vec<_> = path.split('/').collect();
        match (controller, &names[..]) {
            ("" | "name=systemd", ["user.slice", user, place, rest @ ..]) if *user == slice => {
                let session = place.starts_with("session-") && place.ends_with(".scope");
                // The desktop's own programs and those it starts. Containers are in user.slice.
                let desktop =
                    *place == manager && matches!(rest, ["app.slice" | "session.slice", ..]);
                (session || desktop).then_some(*place)
            }
            // WSL with systemd keeps what wsl.exe starts here. Elsewhere it cannot appear: only
            // root makes cgroups at the top, and systemd's own names there end in a unit type.
            ("", ["non-systemd"]) => Some(names[0]),
            // elogind names a login's cgroup by its number alone.
            ("" | "name=elogind", [id, ..]) => {
                let digits = id.strip_prefix('c').unwrap_or(id);
                (!digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())).then_some(*id)
            }
            _ => None,
        }
    })
}

/// A tab's program is the window's child and leads a session of its own. What else the window
/// starts stays in the window's session. The walk is bounded: parents can change meanwhile.
fn in_tab(mut pid: u32, window: u32, read: impl Fn(u32, &str) -> Option<String>) -> bool {
    for _ in 0..128 {
        let Some((parent, session)) = read(pid, "stat").and_then(|line| parents(&line)) else {
            return false;
        };
        if parent == window {
            return session == pid;
        }
        pid = parent;
    }
    false
}

/// Parent and session of a `stat` line. The program chooses the text in the parentheses.
fn parents(stat: &str) -> Option<(u32, u32)> {
    let mut fields = stat.rsplit_once(')')?.1.split_ascii_whitespace().skip(1);
    Some((fields.next()?.parse().ok()?, fields.nth(1)?.parse().ok()?))
}
