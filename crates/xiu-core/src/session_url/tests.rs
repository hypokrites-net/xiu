use super::*;
use std::path::Path;

#[test]
fn only_exact_profiles_never_get_or_query_dispatch() {
    assert!(matches!(resolve("shell://"), Ok(Launch::DesktopShell)));
    assert!(matches!(resolve("wsl://"), Ok(Launch::Wsl)));
    for invalid in [
        "",
        "shell:",
        "shell:///",
        "shell://host",
        "shell://?cmd=id",
        "wsl://name",
        "ssh://",
        "ssh://notgranted",
        "mailto://a",
        "http://a",
        "ftps://a",
        "javascript://a",
        "shell://\0",
        "shell://\n",
        "GET /?url=shell:// HTTP/1.1",
        "?url=wsl://",
        "shell://#file://x",
        " Shell://",
        "SHELL://",
    ] {
        assert!(resolve(invalid).is_err(), "{invalid:?}");
    }
}

#[test]
fn ssh_takes_a_user_a_host_and_a_port_and_ends_options() {
    for (url, expected) in [
        (
            "ssh://A._-1@host-1.test:2222",
            ["-p", "2222", "--", "A._-1@host-1.test"],
        ),
        ("ssh://a@other", ["-p", "22", "--", "a@other"]),
    ] {
        let Ok(Launch::DesktopSsh { args }) = resolve(url) else {
            panic!("{url}")
        };
        assert_eq!(args, expected);
    }
}

#[test]
fn ssh_rejects_invalid_names_and_ports() {
    for body in [
        "@h",
        "a@",
        "a@b@h",
        "-oProxyCommand=x@h",
        "-x@h",
        "a@-x",
        "x:y@h",
        "a@h/command",
        "a@h?cmd=id",
        "a@h#fragment",
        "a%20@h",
        "a@h%00",
        "a b@h",
        "a@h x",
        "a@h:",
        "a@h:0",
        "a@h:65536",
        "a@h:+22",
        "a@h:-1",
        "a@h:1:2",
        "a@h;id",
        "a@h\n",
        "é@h",
        "a@é",
    ] {
        let url = format!("ssh://{body}");
        assert_eq!(resolve(&url).unwrap_err(), Refusal::Syntax, "{body:?}");
    }
}

#[test]
fn telnet_takes_a_host_and_a_port_and_never_a_login() {
    let Ok(Launch::Telnet { host, port }) = resolve("telnet://[::1]:2323") else {
        panic!()
    };
    assert_eq!((host.as_str(), port), ("::1", 2323));
    for (url, reason) in [
        ("telnet://", Refusal::Syntax),
        ("TELNET://box", Refusal::Scheme),
        ("telnet://box\n", Refusal::Syntax),
        ("telnet://ada:secret@box", Refusal::Login),
    ] {
        assert_eq!(resolve(url).unwrap_err(), reason, "{url:?}");
    }
}

#[test]
fn https_is_viewer_data_whatever_its_host() {
    let url = "https://example.test/open?url=shell://#top";
    let Ok(Launch::Viewer(viewer)) = resolve(url) else {
        panic!()
    };
    assert_eq!(viewer.as_str(), url);
    for invalid in [
        "https://",
        "https:///x",
        "https://?x",
        "https:// x",
        "https://x\\y",
        "https://a@b",
        "https://a:b@h",
        "https://a:65536",
    ] {
        assert!(resolve(invalid).is_err(), "{invalid}");
    }
    for url in [
        "https://169.254.169.254/",
        "https://0xa9fea9fe/",
        "https://[::ffff:a9fe:a9fe]/",
        "https://[fd00:ec2::254]/latest/meta-data/",
        "https://[fe80::1]/",
        "https://[::1]/",
        "https://100.100.100.200/",
        "https://127.0.0.1/",
        "https://10.0.0.1/",
        "https://192.168.1.1/",
        "https://203.0.113.5/",
        "https://[2001:db8::1]/",
    ] {
        assert!(matches!(resolve(url), Ok(Launch::Viewer(_))), "{url}");
    }
}

#[test]
fn a_drive_has_a_second_way_to_be_written() {
    if !cfg!(windows) {
        assert_eq!(resolve("ntfs://C/a").unwrap_err(), Refusal::Scheme);
        return;
    }
    for (url, path) in [
        ("ntfs://C/a b/c", "C:/a b/c"),
        ("ntfs://C:/a", "C:/a"),
        ("ntfs://d", "d:/"),
        ("ntfs://", ""),
    ] {
        assert!(
            matches!(resolve(url), Ok(Launch::DesktopFile(p)) if p == Path::new(path)),
            "{url}"
        );
    }
    for no in ["ntfs://CD/a", "ntfs:///a", "ntfs://1/a", "ntfs://C/a?b"] {
        assert_eq!(resolve(no).unwrap_err(), Refusal::Syntax, "{no}");
    }
}

#[test]
fn a_folder_elsewhere_has_a_login_and_a_literal_path() {
    for (url, end, at, attached) in [
        ("sftp://a@host", ["-p", "22", "--", "a@host"], "", false),
        (
            "sftp://a@host:2222/b c/d",
            ["-p", "2222", "--", "a@host"],
            "/b c/d",
            false,
        ),
        ("sshfs://a@host/", ["-p", "22", "--", "a@host"], "/", true),
    ] {
        let Ok(Launch::Sftp { args, path, attach }) = resolve(url) else {
            panic!("{url}")
        };
        assert_eq!(args, end, "{url}");
        assert_eq!((path.as_str(), attach), (at, attached), "{url}");
    }
    for (url, who, at, number, folder) in [
        ("ftp://host", None, "host", 21, ""),
        ("ftp://a@host:2121/pub", Some("a"), "host", 2121, "/pub"),
        ("ftp://[::1]/x", None, "::1", 21, "/x"),
    ] {
        let Ok(Launch::Ftp {
            user,
            host,
            port,
            path,
        }) = resolve(url)
        else {
            panic!("{url}")
        };
        assert_eq!(
            (user.as_deref(), host.as_str(), port, path.as_str()),
            (who, at, number, folder)
        );
    }
}

#[test]
fn a_folder_elsewhere_takes_no_password_no_steps_up_and_no_escapes() {
    for (url, refusal) in [
        ("sftp://a:b@host", Refusal::Login),
        ("sftp://a:b/c@host", Refusal::Login),
        ("sshfs://a:b@host", Refusal::Login),
        ("ftp://a:b@host", Refusal::Login),
        ("ftp://a:b/c@host", Refusal::Login),
        ("ftp://a@b@host", Refusal::Login),
        ("ftps://host", Refusal::Secure),
        ("sftp://host", Refusal::Syntax),
        ("sftp://-a@host", Refusal::Syntax),
        ("sftp://a@host/../b", Refusal::Syntax),
        ("sftp://a@host//b", Refusal::Syntax),
        ("sftp://a@host/%2e", Refusal::Syntax),
        ("ftp://", Refusal::Syntax),
        ("ftp://a b@host", Refusal::Syntax),
        ("ftp://host/a\nDELE b", Refusal::Syntax),
        ("ftp://host/a/..", Refusal::Syntax),
        ("ftp://host:0/", Refusal::Syntax),
    ] {
        assert_eq!(resolve(url).unwrap_err(), refusal, "{url}");
    }
}

#[test]
fn a_file_is_a_literal_path_without_escapes_authority_or_query() {
    assert!(matches!(resolve("file://path"), Ok(Launch::DesktopFile(p)) if p == Path::new("path")));
    #[cfg(windows)]
    assert!(
        matches!(resolve("file:///C:/a b.txt"), Ok(Launch::DesktopFile(p)) if p == Path::new("C:/a b.txt"))
    );
    #[cfg(not(windows))]
    assert!(
        matches!(resolve("file:///a b.txt"), Ok(Launch::DesktopFile(p)) if p == Path::new("/a b.txt"))
    );
    assert!(matches!(resolve("file://"), Ok(Launch::DesktopFile(p)) if p == Path::new("")));
    for invalid in [
        "file://%2e%2e/Cargo.toml",
        "file://lib.rs?query",
        "file://lib.rs#fragment",
        "file://..\\Cargo.toml",
        "file:////server/share",
    ] {
        assert_eq!(resolve(invalid).unwrap_err(), Refusal::Syntax, "{invalid}");
    }
}

#[test]
fn a_share_is_a_computer_and_a_literal_path_written_in_either_way() {
    for (url, computer, path) in [
        ("smb://box", "box", ""),
        ("smb://box/", "box", ""),
        ("smb://Box.lan/Films", "Box.lan", "/Films"),
        ("smb://10.0.0.2/my films/a b/", "10.0.0.2", "/my films/a b"),
        (r"\\box", "box", ""),
        (r"\\box\films\old", "box", "/films/old"),
        (r"\\box\c$\", "box", "/c$"),
    ] {
        let Ok(Launch::Share {
            computer: c,
            path: p,
        }) = resolve(url)
        else {
            panic!("{url}")
        };
        assert_eq!((c.as_str(), p.as_str()), (computer, path), "{url}");
    }
}

#[test]
fn a_share_takes_no_name_no_password_no_port_and_no_step_that_is_not_one() {
    for (url, refusal) in [
        ("smb://ada:SECRET@box/films", Refusal::Login),
        ("smb://ada:SEC/RET@box/films", Refusal::Login),
        ("smb://home;ada:SECRET@box/films", Refusal::Login),
        (r"\\ada:SECRET@box\films", Refusal::Login),
        ("smb://ada@box/films", Refusal::Syntax),
        ("smb://box:445/films", Refusal::Syntax),
        ("smb://", Refusal::Syntax),
        ("smb:///films", Refusal::Syntax),
        ("smb://../films", Refusal::Syntax),
        ("smb://.box/films", Refusal::Syntax),
        ("smb://-box/films", Refusal::Syntax),
        ("smb://box/../films", Refusal::Syntax),
        ("smb://box/films/..", Refusal::Syntax),
        ("smb://box//films", Refusal::Syntax),
        ("smb://box/films/a:b", Refusal::Syntax),
        ("smb://box/films/a*", Refusal::Syntax),
        ("smb://box/films/%2e%2e", Refusal::Syntax),
        ("smb://box/films?x", Refusal::Syntax),
        ("smb://box/films\\..", Refusal::Syntax),
        ("smb://box/a\nb", Refusal::Syntax),
        (r"\\", Refusal::Syntax),
        (r"\\?\C:\Windows", Refusal::Syntax),
        (r"\\.\pipe\x", Refusal::Syntax),
        (r"\\box\..\films", Refusal::Syntax),
        (r"\\box\films/../x", Refusal::Syntax),
        (r"\\box/films", Refusal::Syntax),
        (r"\\box\films/old", Refusal::Syntax),
        (r"\\box\\films", Refusal::Syntax),
        (r"\box\films", Refusal::Syntax),
        (r"x\\box\films", Refusal::Syntax),
    ] {
        assert_eq!(resolve(url).unwrap_err(), refusal, "{url}");
    }
    assert!(remote_is_valid("smb://box/films") && !remote_is_valid("smb://a:b@box/films"));
    assert!(remote_is_valid(r"\\box\films") && !remote_is_valid(r"\\a:b@box\films"));
}

/// Reason: the folder explorer asks this rule by itself for every step of a path on a share, without the address
/// rules in front of it, so the rule alone must refuse a step that leads up or stays in place.
#[test]
fn a_step_into_a_share_is_never_a_dot_or_two() {
    assert!(is_share_step("films") && is_share_step("my films") && is_share_step("..."));
    assert!(!is_share_step(".."));
    assert!(!is_share_step("."));
    assert!(!is_share_step(""));
}
