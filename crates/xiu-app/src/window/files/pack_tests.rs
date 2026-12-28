use super::super::super::fake::{Node, Tree};
use super::*;

/// Runs one job on a made-up place and gives what it told.
fn run(tree: &Tree, act: Act, items: &[&str], into: &str) -> Vec<String> {
    let link = tree.link("sftp://ada@example.test");
    let order = Order {
        act,
        from: link.clone(),
        items: items.iter().map(|item| item.as_bytes().to_vec()).collect(),
        files: HashSet::new(),
        to: Some((link, into.into())),
    };
    let job = Job::new(order, || {});
    job.run();
    let state = job.state();
    assert_eq!(state.end, Some(End::Done));
    state.faults.clone()
}

/// Bytes that no packing makes fewer.
fn noise(long: usize) -> Vec<u8> {
    let mut seed = 0x2545_f491_4f6c_dd1du64;
    let mut next = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed >> 32) as u8
    };
    (0..long).map(|_| next()).collect()
}

/// An archive with one thing in it that is stored as it is, under any name.
fn archive(name: &[u8], bytes: &[u8], change: impl Fn(&mut Packed)) -> Vec<u8> {
    let mut of = Packed {
        name: name.to_vec(),
        flags: UTF8,
        method: 0,
        when: (0, 0x21),
        sum: sum(0, bytes),
        packed: bytes.len() as u64,
        size: bytes.len() as u64,
        mode: 0,
        at: 0,
    };
    change(&mut of);
    // In front of the bytes the sizes stand, too: the name ends in `/` for that.
    let mut front = head(&of, true);
    front.drain(4..6);
    front[0..4].copy_from_slice(&LOCAL.to_le_bytes());
    front.truncate(30);
    front.extend(&of.name);
    let mut out = [&front[..], bytes].concat();
    let list_at = out.len();
    let mut list = head(&of, true);
    list[38..42].copy_from_slice(&(of.mode << 16).to_le_bytes());
    out.extend(&list);
    out.extend(END.to_le_bytes());
    out.extend([0; 4]);
    out.extend([1, 0, 1, 0]);
    out.extend((list.len() as u32).to_le_bytes());
    out.extend((list_at as u32).to_le_bytes());
    out.extend([0, 0]);
    out
}

#[test]
fn the_check_sum_is_the_one_of_every_zip_program() {
    assert_eq!(sum(0, b""), 0);
    assert_eq!(sum(0, b"123456789"), 0xcbf4_3926);
    assert_eq!(sum(sum(0, b"1234"), b"56789"), 0xcbf4_3926);
}

#[test]
fn what_is_packed_comes_back_as_it_was_and_nothing_is_written_over() {
    let tree = Tree::new(&[
        "/in/",
        "/in/a.txt",
        "/in/sub/",
        "/in/sub/b.txt",
        "/in/sub/empty/",
        "/in/sub/link -> ",
        "/one.txt",
    ]);
    // More than one piece, and what packs well and what does not.
    let large = noise(700_000);
    tree.put("/in/large.bin", &large);
    tree.put("/in/zeros.bin", &vec![0; 600_000]);
    tree.put("/in/none", b"");
    let told = run(&tree, Act::Zip, &["/in", "/one.txt"], "/");
    assert_eq!(told, ["link: a link is not packed"]);
    let packed = tree.file("/Archive.zip").expect("the archive is there");
    assert!(
        packed.len() > 700_000 && packed.len() < 800_000,
        "{}",
        packed.len()
    );
    assert!(!tree.paths().iter().any(|path| path.contains(PART)));
    // A second time it gets a name of its own, and the first one stays.
    run(&tree, Act::Zip, &["/one.txt"], "/");
    assert!(tree.file("/one.txt.zip").is_some());
    run(&tree, Act::Zip, &["/one.txt"], "/");
    assert!(tree.file("/one.txt (2).zip").is_some());
    assert_eq!(tree.file("/Archive.zip").unwrap(), packed);

    let before = tree.paths();
    assert_eq!(run(&tree, Act::Unzip, &["/Archive.zip"], "/"), [""; 0]);
    for (path, bytes) in [
        ("/Archive/in/a.txt", &b"/in/a.txt"[..]),
        ("/Archive/in/sub/b.txt", b"/in/sub/b.txt"),
        ("/Archive/in/large.bin", &large),
        ("/Archive/in/zeros.bin", &[0; 600_000]),
        ("/Archive/in/none", b""),
        ("/Archive/one.txt", b"/one.txt"),
    ] {
        assert!(tree.file(path).as_deref() == Some(bytes), "{path}");
    }
    assert_eq!(
        tree.get().nodes.get(&b"/Archive/in/sub/empty"[..]),
        Some(&Node::Folder)
    );
    // Unpacked again, it is a folder of its own, and what was there is as it was.
    tree.put("/Archive/one.txt", b"mine");
    run(&tree, Act::Unzip, &["/Archive.zip"], "/");
    assert_eq!(tree.file("/Archive (2)/one.txt").unwrap(), b"/one.txt");
    assert_eq!(tree.file("/Archive/one.txt").unwrap(), b"mine");
    assert!(before.iter().all(|path| tree.paths().contains(path)));
}

#[test]
fn a_name_in_an_archive_never_leads_out_of_the_new_folder() {
    for name in [
        "../out.txt",
        "/out.txt",
        "a/../../out.txt",
        "a//b",
        "./a",
        "a\0b",
    ] {
        let tree = Tree::new(&["/d/"]);
        tree.put("/d/bad.zip", &archive(name.as_bytes(), b"x", |_| {}));
        let told = run(&tree, Act::Unzip, &["/d/bad.zip"], "/d");
        assert_eq!(told.len(), 1, "{name}: {told:?}");
        let paths = tree.paths();
        assert_eq!(paths, ["/d", "/d/bad", "/d/bad.zip"], "{name}");
    }
    // A backslash is a step on a server that runs Windows, and nobody knows of a server what it runs.
    for address in ["smb://box", "sftp://ada@example.test"] {
        let tree = Tree::new(&["/d/"]);
        tree.put("/d/a.zip", &archive(b"..\\up", b"x", |_| {}));
        let link = tree.link(address);
        let order = Order {
            act: Act::Unzip,
            from: link.clone(),
            items: vec![b"/d/a.zip".to_vec()],
            files: HashSet::new(),
            to: Some((link, b"/d".to_vec())),
        };
        let job = Job::new(order, || {});
        job.run();
        assert_eq!(tree.paths(), ["/d", "/d/a", "/d/a.zip"], "{address}");
        assert_eq!(job.state().faults.len(), 1, "{address}");
    }
    // By the rules of Windows on a share, and as a name like any other elsewhere.
    for (address, there) in [("smb://box", false), ("sftp://ada@example.test", true)] {
        let tree = Tree::new(&["/d/"]);
        tree.put("/d/a.zip", &archive(b"up:x", b"x", |_| {}));
        let link = tree.link(address);
        let order = Order {
            act: Act::Unzip,
            from: link.clone(),
            items: vec![b"/d/a.zip".to_vec()],
            files: HashSet::new(),
            to: Some((link, b"/d".to_vec())),
        };
        let job = Job::new(order, || {});
        job.run();
        assert_eq!(tree.file("/d/a/up:x").is_some(), there, "{address}");
        assert_eq!(job.state().faults.is_empty(), there);
    }
}

#[test]
fn what_an_archive_says_of_itself_is_checked_before_and_after() {
    let unpack = |bytes: Vec<u8>| {
        let tree = Tree::new(&["/d/"]);
        tree.put("/d/a.zip", &bytes);
        let told = run(&tree, Act::Unzip, &["/d/a.zip"], "/d");
        (told.join(" "), tree.paths())
    };
    let whole = archive(b"in/a.txt", b"words", |_| {});
    let (told, paths) = unpack(whole.clone());
    assert_eq!(told, "");
    assert_eq!(
        paths,
        ["/d", "/d/a", "/d/a.zip", "/d/a/in", "/d/a/in/a.txt"]
    );
    // Another sum, a longer size, a link, a password, another way of packing: told, and no file of it stays.
    type Change = fn(&mut Packed);
    let changes: [(Change, &str); 6] = [
        (|of| of.sum ^= 1, "damaged"),
        (|of| of.size += 1, "damaged"),
        (|of| of.size -= 1, "more is in it"),
        (|of| of.mode = 0o120_777, "a link is not unpacked"),
        (|of| of.flags |= LOCKED, "locked with a password"),
        (|of| of.method = 12, "not read here"),
    ];
    for (change, why) in changes {
        let (told, paths) = unpack(archive(b"a.txt", b"words", change));
        assert!(told.contains(why), "{why}: {told}");
        assert_eq!(paths, ["/d", "/d/a", "/d/a.zip"], "{why}");
    }
    // What says that far more is in it than can be is not begun, and neither is what is no archive.
    let (told, paths) = unpack(archive(b"a", b"x", |of| of.size = 3_000_000_000));
    assert!(told.contains("more is in it than can be"), "{told}");
    assert_eq!(paths, ["/d", "/d/a.zip"]);
    for bytes in [
        b"no archive at all, only words".to_vec(),
        Vec::new(),
        whole[..whole.len() - 5].to_vec(),
    ] {
        let (told, paths) = unpack(bytes);
        assert!(told.contains("no zip archive"), "{told}");
        assert_eq!(paths, ["/d", "/d/a.zip"]);
    }
    let mut long = whole.clone();
    let end = long.len() - 22;
    long[end + 16..end + 20].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(unpack(long).0.contains("long form"));
    // Bytes that are no packed bytes at all.
    let (told, paths) = unpack(archive(b"a.txt", &[0xff; 40], |of| of.method = 8));
    assert!(told.contains("damaged"), "{told}");
    assert_eq!(paths, ["/d", "/d/a", "/d/a.zip"]);
}

#[test]
fn a_stop_leaves_no_half_archive() {
    let tree = Tree::new(&["/a.bin"]);
    tree.put("/a.bin", &noise(1_000_000));
    let link = tree.link("sftp://ada@example.test");
    let order = Order {
        act: Act::Zip,
        from: link.clone(),
        items: vec![b"/a.bin".to_vec()],
        files: HashSet::new(),
        to: Some((link, b"/".to_vec())),
    };
    let job = Job::new(order, || {});
    job.stop();
    job.run();
    assert_eq!(job.state().end, Some(End::Stopped));
    assert_eq!(tree.paths(), ["/a.bin"]);
    // And a connection that goes while it is written is told as lost, to go on later.
    tree.get().breaks = Some(1);
    let order = Order {
        act: Act::Zip,
        from: tree.link("sftp://ada@example.test"),
        items: vec![b"/a.bin".to_vec()],
        files: HashSet::new(),
        to: Some((tree.link("sftp://ada@example.test"), b"/".to_vec())),
    };
    let job = Job::new(order, || {});
    job.run();
    assert!(matches!(job.state().end, Some(End::Lost(_))));
    // The beginning could not be taken away then. Whoever goes on gets the whole archive, and the beginning goes.
    assert_eq!(tree.paths(), ["/a.bin", "/a.bin.zip.xiu-part"]);
    again(&tree, &job);
    assert_eq!(job.state().end, Some(End::Done));
    assert_eq!(job.state().faults, [""; 0]);
    assert_eq!(tree.paths(), ["/a.bin", "/a.bin.zip"]);
    // A beginning that somebody else left there is not written into, and holds nothing up.
    tree.put("/a.bin (2).zip.xiu-part", b"somebody's");
    assert_eq!(run(&tree, Act::Zip, &["/a.bin"], "/"), [""; 0]);
    assert!(tree.file("/a.bin (2).zip").is_some());
    assert_eq!(tree.file("/a.bin (2).zip.xiu-part").unwrap(), b"somebody's");
}

/// Somebody goes on with a job whose connection went: the place is there again.
fn again(tree: &Tree, job: &Arc<Job>) {
    {
        let mut inside = tree.get();
        (inside.breaks, inside.broken, inside.written) = (None, false, 0);
    }
    job.go_on(Some(&tree.link("sftp://ada@example.test")));
    let limit = Instant::now() + Duration::from_secs(20);
    while job.state().end.is_none() {
        assert!(Instant::now() < limit, "it did not go on");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn unpacking_goes_on_in_its_folder_after_a_lost_connection_and_leaves_no_half_file() {
    let tree = Tree::new(&["/in/", "/in/a.txt"]);
    let (first, second) = (noise(PIECE * 2), noise(PIECE * 3));
    tree.put("/in/b.bin", &first);
    tree.put("/in/c.bin", &second);
    run(&tree, Act::Zip, &["/in"], "/");
    let before = tree.paths();
    // It goes while the last file is written.
    tree.get().written = 0;
    tree.get().breaks = Some(PIECE * 3);
    let link = tree.link("sftp://ada@example.test");
    let order = Order {
        act: Act::Unzip,
        from: link.clone(),
        items: vec![b"/in.zip".to_vec()],
        files: HashSet::new(),
        to: Some((link, b"/".to_vec())),
    };
    let job = Job::new(order, || {});
    job.run();
    assert!(matches!(job.state().end, Some(End::Lost(_))));
    let half = tree.file("/in (2)/in/c.bin").expect("a half file");
    assert!(half.len() < second.len());
    again(&tree, &job);
    assert_eq!(job.state().end, Some(End::Done));
    assert_eq!(job.state().faults, [""; 0]);
    assert_eq!(tree.file("/in (2)/in/b.bin").unwrap(), first);
    assert_eq!(tree.file("/in (2)/in/c.bin").unwrap(), second);
    assert_eq!(tree.paths().len(), before.len() + 5, "one folder, not two");
    // And whoever gives up instead keeps no half file.
    tree.get().written = 0;
    tree.get().breaks = Some(PIECE * 3);
    let link = tree.link("sftp://ada@example.test");
    let order = Order {
        act: Act::Unzip,
        from: link.clone(),
        items: vec![b"/in.zip".to_vec()],
        files: HashSet::new(),
        to: Some((link, b"/".to_vec())),
    };
    let job = Job::new(order, || {});
    job.run();
    assert!(tree.file("/in (3)/in/c.bin").is_some());
    tree.get().broken = false;
    job.forget();
    assert!(tree.file("/in (3)/in/c.bin").is_none());
}

#[test]
fn two_of_one_name_are_not_one_in_the_archive_and_an_archive_is_not_packed_into_itself() {
    let tree = Tree::new(&["/a/", "/a/x.txt", "/b/", "/b/x.txt", "/b/y.txt"]);
    let told = run(&tree, Act::Zip, &["/a/x.txt", "/b/x.txt", "/b/y.txt"], "/a");
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(told[0].contains("another of this name"), "{told:?}");
    run(&tree, Act::Unzip, &["/a/Archive.zip"], "/a");
    assert_eq!(tree.file("/a/Archive/x.txt").unwrap(), b"/a/x.txt");
    assert_eq!(tree.file("/a/Archive/y.txt").unwrap(), b"/b/y.txt");
    // The archive is written into the folder that is packed: it is not one of the things in it.
    let tree = Tree::new(&["/w/", "/w/a.txt"]);
    assert_eq!(run(&tree, Act::Zip, &["/w"], "/w"), [""; 0]);
    run(&tree, Act::Unzip, &["/w/w.zip"], "/");
    assert_eq!(
        tree.paths(),
        [
            "/w",
            "/w/a.txt",
            "/w/w",
            "/w/w.zip",
            "/w/w/w",
            "/w/w/w/a.txt"
        ]
    );
    // Each archive is unpacked beside itself, wherever the first of them is.
    let tree = Tree::new(&["/p/", "/q/", "/q/f"]);
    run(&tree, Act::Zip, &["/q/f"], "/q");
    assert_eq!(run(&tree, Act::Unzip, &["/q/f.zip"], "/p"), [""; 0]);
    assert!(
        tree.file("/q/f/f").is_none(),
        "a file of that name is there"
    );
    assert_eq!(tree.file("/q/f (2)/f").unwrap(), b"/q/f");
}
