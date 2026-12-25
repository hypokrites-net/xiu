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
        "file://",
        "mailto://a",
        "http://a",
        "ftp://a",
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
