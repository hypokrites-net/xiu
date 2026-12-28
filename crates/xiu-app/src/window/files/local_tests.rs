use super::*;
use crate::page::tests::Folder;

fn at(folder: &Folder, name: &str) -> Vec<u8> {
    join(&bytes(&folder.0), name.as_bytes())
}

fn names(local: &mut Local, path: &[u8]) -> Vec<(String, Kind)> {
    let mut all = Vec::new();
    local
        .list(path, &mut |batch| {
            all.extend(batch);
            true
        })
        .unwrap();
    let mut all: Vec<_> = all
        .into_iter()
        .map(|e| (String::from_utf8(e.name).unwrap(), e.kind))
        .collect();
    all.sort_by(|a, b| a.0.cmp(&b.0));
    all
}

#[test]
fn a_real_folder_is_listed_written_and_cleared() {
    let folder = Folder::new();
    let mut local = Local::default();
    local.make_folder(&at(&folder, "sub")).unwrap();
    let file = at(&folder, "ä b.txt");
    local.make_file(&file).unwrap();
    local.write(&file, 0, b"hello").unwrap();
    local.write(&file, 5, b" you").unwrap();
    local.close().unwrap();
    assert_eq!(local.read(&file, 6, 100).unwrap(), b"you");
    assert_eq!(local.read(&file, 9, 100).unwrap(), b"");
    assert_eq!(local.facts(&file).unwrap().size, Some(9));
    let all = names(&mut local, &bytes(&folder.0));
    assert_eq!(
        all,
        [("sub".into(), Kind::Folder), ("ä b.txt".into(), Kind::File)]
    );
    assert!(
        local
            .room(&file[..file.len() - 9])
            .is_some_and(|free| free > 0)
    );

    let other = at(&folder, "sub/c.txt");
    local.rename(&file, &other).unwrap();
    assert_eq!(local.facts(&file).unwrap_err().why, Why::NotFound);
    assert!(
        local.delete(&at(&folder, "sub"), true).is_err(),
        "not empty"
    );
    local.delete(&other, false).unwrap();
    local.delete(&at(&folder, "sub"), true).unwrap();
    assert!(names(&mut local, &bytes(&folder.0)).is_empty());
}

#[test]
fn nothing_that_is_there_is_made_again_or_renamed_onto() {
    let folder = Folder::new();
    fs::write(folder.0.join("a"), "a").unwrap();
    fs::write(folder.0.join("b"), "b").unwrap();
    let mut local = Local::default();
    let (a, b) = (at(&folder, "a"), at(&folder, "b"));
    assert_eq!(local.make_file(&b).unwrap_err().why, Why::Exists);
    assert_eq!(local.make_folder(&b).unwrap_err().why, Why::Exists);
    assert_eq!(local.rename(&a, &b).unwrap_err().why, Why::Exists);
    assert_eq!(fs::read(folder.0.join("b")).unwrap(), b"b");
}

#[test]
fn a_path_that_would_mean_something_else_is_refused() {
    for path in [&b"relative"[..], b"", b"\\\\host\\share", b"//host/share/a"] {
        if cfg!(windows) || !path.starts_with(b"/") {
            assert!(native(path).is_err(), "{path:?}");
        }
    }
    if cfg!(windows) {
        for path in ["C:/a:stream", "C:/a/../b", "C:/a\\b", "C:a", "/a", "C:"] {
            assert!(native(path.as_bytes()).is_err(), "{path}");
        }
        assert_eq!(native(b"C:/a/b").unwrap(), Path::new(r"\\?\C:\a\b"));
        assert_eq!(bytes(Path::new(r"\\?\C:\a\b")), b"C:/a/b");
        let roots = names(&mut Local::default(), b"");
        assert!(
            roots
                .iter()
                .all(|(name, kind)| name.len() == 2 && *kind == Kind::Folder)
        );
        assert!(!roots.is_empty());
    }
}

#[cfg(unix)]
#[test]
fn a_link_is_told_as_one_and_neither_read_nor_written_through() {
    let folder = Folder::new();
    fs::create_dir(folder.0.join("real")).unwrap();
    fs::write(folder.0.join("real/f"), "secret").unwrap();
    std::os::unix::fs::symlink(folder.0.join("real/f"), folder.0.join("l")).unwrap();
    std::os::unix::fs::symlink(folder.0.join("real"), folder.0.join("d")).unwrap();
    let mut local = Local::default();
    let link = at(&folder, "l");
    assert_eq!(local.facts(&link).unwrap().kind, Kind::Link);
    assert!(local.read(&link, 0, 10).is_err() && local.write(&link, 0, b"x").is_err());
    local.delete(&link, false).unwrap();
    local.delete(&at(&folder, "d"), false).unwrap();
    assert_eq!(fs::read(folder.0.join("real/f")).unwrap(), b"secret");
}

#[test]
fn the_bin_keeps_a_thing_and_where_it_was() {
    let folder = Folder::new();
    let mut local = Local::default();
    for text in ["1", "2"] {
        fs::write(folder.0.join("a b.txt"), text).unwrap();
        local.recycle(&at(&folder, "a b.txt")).unwrap();
    }
    let bin = folder.0.join("Trash");
    assert_eq!(fs::read(bin.join("files/a b.txt")).unwrap(), b"1");
    assert_eq!(fs::read(bin.join("files/a b (2).txt")).unwrap(), b"2");
    let info = fs::read_to_string(bin.join("info/a b.txt.trashinfo")).unwrap();
    assert!(
        info.starts_with("[Trash Info]\nPath=") && info.contains("/a%20b.txt\nDeletionDate=20")
    );
    assert!(
        local
            .recycle(if cfg!(windows) { b"C:/" } else { b"/" })
            .is_err()
    );
}
