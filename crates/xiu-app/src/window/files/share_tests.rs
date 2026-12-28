use super::super::fake::Tree;
use super::*;
use crate::page::tests::Folder;
use std::sync::Mutex;
use std::sync::atomic::AtomicUsize;
use std::sync::mpsc::Receiver;
use std::time::Instant;

const SHORT: Duration = Duration::from_millis(40);

/// A computer that answers only when the test lets it.
struct Slow {
    gate: Receiver<()>,
    batches: Arc<AtomicUsize>,
}

impl Source for Slow {
    fn first(&mut self) -> Done<Vec<u8>> {
        Ok(b"/".to_vec())
    }

    /// Without an end, as long as more is wanted.
    fn list(&mut self, _: &[u8], each: &mut dyn FnMut(Vec<Entry>) -> bool) -> Done<()> {
        while each(vec![share_entry("x")]) {
            self.batches.fetch_add(1, Ordering::SeqCst);
        }
        Ok(())
    }

    fn facts(&mut self, _: &[u8]) -> Done<Entry> {
        let _ = self.gate.recv();
        Ok(share_entry("late"))
    }

    fn read(&mut self, _: &[u8], _: u64, _: usize) -> Done<Vec<u8>> {
        Ok(Vec::new())
    }

    fn make_file(&mut self, _: &[u8]) -> Done<()> {
        Ok(())
    }

    fn write(&mut self, _: &[u8], _: u64, _: &[u8]) -> Done<()> {
        Ok(())
    }

    fn close(&mut self) -> Done<()> {
        Ok(())
    }

    fn make_folder(&mut self, _: &[u8]) -> Done<()> {
        Ok(())
    }

    fn rename(&mut self, _: &[u8], _: &[u8]) -> Done<()> {
        Ok(())
    }

    fn delete(&mut self, _: &[u8], _: bool) -> Done<()> {
        Ok(())
    }

    /// The window of the system stays open as long as the person wants.
    fn signer(&mut self, _: &[u8]) -> Done<Signer> {
        Ok(Box::new(|| {
            std::thread::sleep(SHORT * 4);
            Ok(())
        }))
    }
}

fn slow() -> (Apart, Sender<()>, Arc<AtomicUsize>) {
    let (open, gate) = channel();
    let batches = Arc::new(AtomicUsize::new(0));
    let slow = Slow {
        gate,
        batches: batches.clone(),
    };
    (Apart::new(Box::new(slow), SHORT), open, batches)
}

#[test]
fn a_computer_that_does_not_answer_is_given_up_after_a_moment_and_holds_nothing_up() {
    let (mut apart, open, _) = slow();
    let begun = Instant::now();
    let late = apart.facts(b"/a").unwrap_err();
    assert_eq!(
        (late.why, late.words.as_str()),
        (Why::Lost, "The other computer does not answer.")
    );
    // The call that hangs is not waited for a second time.
    let at_once = Instant::now();
    assert_eq!(apart.first().unwrap_err().why, Why::Lost);
    assert_eq!(apart.room(b"/a"), None);
    assert!(at_once.elapsed() < SHORT, "{:?}", at_once.elapsed());
    assert!(begun.elapsed() < Duration::from_secs(5));
    // When it has answered after all, the place can be asked again.
    open.send(()).unwrap();
    let limit = Instant::now() + Duration::from_secs(10);
    while apart.first().is_err() {
        assert!(Instant::now() < limit, "it stayed lost");
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(apart.first().unwrap(), b"/");
}

#[test]
fn a_list_that_is_not_wanted_any_more_stops_and_the_system_s_window_may_take_its_time() {
    let (mut apart, _open, batches) = slow();
    let mut seen = 0;
    let done = apart.list(b"/", &mut |batch| {
        seen += batch.len();
        seen < 3
    });
    assert_eq!((done, seen), (Ok(()), 3));
    // It has ended there, too: the place answers the next call, and nothing more is listed meanwhile.
    assert_eq!(apart.first().unwrap(), b"/");
    let then = batches.load(Ordering::SeqCst);
    std::thread::sleep(SHORT);
    assert_eq!(batches.load(Ordering::SeqCst), then);
    // Longer than a step may take, and not given up; and the place answers before it is over.
    let sign = apart.signer(b"/x").ok().unwrap();
    let waiting = std::thread::spawn(sign);
    assert_eq!(apart.first().unwrap(), b"/");
    assert!(!waiting.is_finished());
    assert_eq!(waiting.join().unwrap(), Ok(()));
}

#[test]
fn what_a_place_says_comes_through_as_it_said_it() {
    let tree = Tree::new(&["/a/", "/a/b.txt"]);
    let mut apart = Apart::new(Box::new(tree.clone()), Duration::from_secs(10));
    let mut names = Vec::new();
    let mut each = |batch: Vec<Entry>| {
        names.extend(batch.into_iter().map(|e| e.name));
        true
    };
    apart.list(b"/a", &mut each).unwrap();
    assert_eq!(names, [b"b.txt".to_vec()]);
    assert_eq!(apart.read(b"/a/b.txt", 1, 4).unwrap(), b"a/b.");
    apart.make_file(b"/a/c").unwrap();
    apart.write(b"/a/c", 0, b"new").unwrap();
    apart.close().unwrap();
    apart.make_folder(b"/d").unwrap();
    apart.rename(b"/a/c", b"/d/c").unwrap();
    apart.delete(b"/a/b.txt", false).unwrap();
    assert_eq!(tree.paths(), ["/a", "/d", "/d/c"]);
    assert_eq!(tree.file("/d/c").unwrap(), b"new");
    assert_eq!(apart.facts(b"/d").unwrap().kind, Kind::Folder);
    assert_eq!(apart.facts(b"/none").unwrap_err().why, Why::NotFound);
    assert_eq!(
        apart.list(b"/none", &mut |_| true).unwrap_err().why,
        Why::NotFound
    );
    assert_eq!(apart.recycle(b"/d").unwrap_err().why, Why::Unsupported);
    assert_eq!(apart.room(b"/"), Some(5_000_000_000));
}

/// A system that has the folders of a test for the shares of the computer `box`.
struct Made {
    root: PathBuf,
    asked: Mutex<Vec<String>>,
}

impl System for Made {
    fn shares(&self, computer: &str) -> Done<Vec<String>> {
        self.asked
            .lock()
            .unwrap()
            .push(format!("shares {computer}"));
        Ok(["films", "..", "a/b", "hidden$", "a:b"]
            .map(String::from)
            .to_vec())
    }

    fn folder(&self, computer: &str, share: &str) -> Done<PathBuf> {
        self.asked
            .lock()
            .unwrap()
            .push(format!("folder {computer} {share}"));
        let folder = self.root.join(share);
        match folder.is_dir() {
            true => Ok(folder),
            false => Err(Fault::new(Why::Unsupported, MISSING)),
        }
    }

    fn sign_in(&self, computer: &str, share: &str) -> Done<()> {
        self.asked
            .lock()
            .unwrap()
            .push(format!("sign {computer} {share}"));
        Ok(())
    }
}

fn made() -> (Folder, Arc<Made>, Shares) {
    let folder = Folder::new();
    let films = folder.0.join("films");
    std::fs::create_dir_all(films.join("old")).unwrap();
    std::fs::write(films.join("a.txt"), "words").unwrap();
    std::fs::write(folder.0.join("secret.txt"), "not shared").unwrap();
    let system = Arc::new(Made {
        root: folder.0.clone(),
        asked: Mutex::default(),
    });
    let shares = Shares::new("box", system.clone());
    (folder, system, shares)
}

fn listed(shares: &mut Shares, path: &[u8]) -> Done<Vec<(String, Kind, bool)>> {
    let mut all = Vec::new();
    shares.list(path, &mut |batch| {
        all.extend(batch);
        true
    })?;
    let mut all: Vec<_> = all
        .into_iter()
        .map(|e| (String::from_utf8(e.name).unwrap(), e.kind, e.hidden))
        .collect();
    all.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(all)
}

#[test]
fn a_computer_shows_its_shares_and_a_share_its_folders_as_the_system_has_them() {
    let (folder, system, mut shares) = made();
    assert_eq!(shares.first().unwrap(), b"/");
    // A name that could be anything but one step down is not shown.
    assert_eq!(
        listed(&mut shares, b"/").unwrap(),
        [
            ("films".into(), Kind::Folder, false),
            ("hidden$".into(), Kind::Folder, true)
        ]
    );
    assert_eq!(
        listed(&mut shares, b"/films").unwrap(),
        [
            ("a.txt".into(), Kind::File, false),
            ("old".into(), Kind::Folder, false)
        ]
    );
    assert_eq!(listed(&mut shares, b"/FILMS/old/").unwrap(), []);
    assert_eq!(shares.facts(b"/films").unwrap().kind, Kind::Folder);
    assert_eq!(shares.facts(b"/").unwrap().kind, Kind::Folder);
    assert_eq!(shares.read(b"/films/a.txt", 1, 3).unwrap(), b"ord");
    shares.make_folder(b"/films/new").unwrap();
    shares.make_file(b"/films/new/b.txt").unwrap();
    shares.write(b"/films/new/b.txt", 0, b"written").unwrap();
    shares.close().unwrap();
    shares
        .rename(b"/films/new/b.txt", b"/films/old/c.txt")
        .unwrap();
    shares.delete(b"/films/new", true).unwrap();
    shares.delete(b"/films/a.txt", false).unwrap();
    let films = folder.0.join("films");
    assert_eq!(std::fs::read(films.join("old/c.txt")).unwrap(), b"written");
    assert!(!films.join("new").exists() && !films.join("a.txt").exists());
    assert!(shares.room(b"/films/old").is_some_and(|free| free > 0));
    assert_eq!(shares.room(b"/"), None);
    // The system was asked once where the share is, and never for a password.
    let asked = system.asked.lock().unwrap().clone();
    assert_eq!(asked, ["shares box", "folder box films"]);
}

#[test]
fn a_name_is_only_text_and_a_share_itself_stays_as_it_is() {
    let (folder, system, mut shares) = made();
    for path in [
        &b"/films/../secret.txt"[..],
        b"/../secret.txt",
        b"/films/./a.txt",
        b"/films//a.txt",
        b"//films/a.txt",
        b"films/a.txt",
        b"",
        b"/films/a.txt:stream",
        b"/films/old\\..\\..\\secret.txt",
        b"/films/a\n",
        b"/films/\xff",
        b"/films/a*",
    ] {
        assert_eq!(
            shares.read(path, 0, 10).unwrap_err().why,
            Why::NotFound,
            "{path:?}"
        );
        assert_eq!(
            shares.facts(path).unwrap_err().why,
            Why::NotFound,
            "{path:?}"
        );
        assert_eq!(
            shares.delete(path, false).unwrap_err().why,
            Why::NotFound,
            "{path:?}"
        );
        assert!(
            listed(&mut shares, path).is_err() || path.is_empty(),
            "{path:?}"
        );
    }
    assert!(
        system.asked.lock().unwrap().is_empty(),
        "the system is not asked for such a name"
    );
    // Nothing is made beside the shares, and none of them is renamed or deleted.
    for done in [
        shares.make_folder(b"/new"),
        shares.make_file(b"/new.txt"),
        shares.delete(b"/films", true),
        shares.rename(b"/films", b"/others"),
        shares.rename(b"/films/a.txt", b"/a.txt"),
        shares.rename(b"/films/a.txt", b"/"),
        shares.write(b"/films", 0, b"x"),
    ] {
        assert_eq!(done.unwrap_err().why, Why::Denied);
    }
    assert_eq!(
        shares.recycle(b"/films/a.txt").unwrap_err().why,
        Why::Unsupported
    );
    let mut there: Vec<_> = std::fs::read_dir(&folder.0)
        .unwrap()
        .map(|item| item.unwrap().file_name().into_string().unwrap())
        .collect();
    there.sort();
    assert_eq!(there, ["films", "secret.txt"]);
    assert!(folder.0.join("films/a.txt").is_file());
    // A share that the system does not have says what is missing.
    let missing = listed(&mut shares, b"/music").unwrap_err();
    assert_eq!(
        (missing.why, missing.words.as_str()),
        (Why::Unsupported, MISSING)
    );
    // Who somebody is, the system asks: for the share, or for the computer where none is named.
    let before = system.asked.lock().unwrap().len();
    let sign = shares.signer(b"/films/old").ok().unwrap();
    // Nothing is asked before the window is wanted.
    assert_eq!(system.asked.lock().unwrap().len(), before);
    sign().unwrap();
    shares.signer(b"/").ok().unwrap()().unwrap();
    // What is no folder of such a computer is no share.
    for path in [&b"/pipe/x"[..], b"/PIPE", b"/mailslot/x", b"/IPC$/x"] {
        assert_eq!(shares.facts(path).unwrap_err().why, Why::NotFound);
        assert!(listed(&mut shares, path).is_err());
    }
    let asked = system.asked.lock().unwrap().clone();
    assert_eq!(
        asked[asked.len() - 2..],
        ["sign box films", "sign box IPC$"]
    );
}

/// Where a share is a folder of this computer, the other computer can lay a link in it.
#[cfg(unix)]
#[test]
fn a_link_that_the_other_computer_laid_out_of_its_share_is_not_followed() {
    let (folder, _, mut shares) = made();
    let films = folder.0.join("films");
    std::os::unix::fs::symlink(&folder.0, films.join("out")).unwrap();
    std::os::unix::fs::symlink("..", films.join("up")).unwrap();
    std::os::unix::fs::symlink("old", films.join("in")).unwrap();
    std::fs::write(films.join("old/kept.txt"), "kept").unwrap();
    // It is shown as what it is.
    let all = listed(&mut shares, b"/films").unwrap();
    assert!(all.contains(&("out".into(), Kind::Link, false)));
    for done in [
        listed(&mut shares, b"/films/out").map(|_| ()),
        shares.read(b"/films/out/secret.txt", 0, 10).map(|_| ()),
        shares.facts(b"/films/out/secret.txt").map(|_| ()),
        shares.make_file(b"/films/out/new.txt"),
        shares.make_folder(b"/films/out/new"),
        shares.read(b"/films/up/secret.txt", 0, 10).map(|_| ()),
        listed(&mut shares, b"/films/up").map(|_| ()),
        shares.delete(b"/films/out/secret.txt", false),
        shares.rename(b"/films/a.txt", b"/films/out/a.txt"),
        shares.rename(b"/films/out/secret.txt", b"/films/got.txt"),
    ] {
        assert_eq!(done.unwrap_err().why, Why::Denied);
    }
    assert_eq!(
        std::fs::read(folder.0.join("secret.txt")).unwrap(),
        b"not shared"
    );
    assert!(!folder.0.join("new.txt").exists() && !films.join("got.txt").exists());
    // One that stays in the share is a folder like any other.
    assert_eq!(
        listed(&mut shares, b"/films/in").unwrap(),
        [("kept.txt".into(), Kind::File, false)]
    );
    assert_eq!(shares.read(b"/films/in/kept.txt", 0, 10).unwrap(), b"kept");
}
