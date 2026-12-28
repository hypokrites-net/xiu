use super::super::fake::{Node, Tree};
use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

const FAR: &str = "sftp://ada@example.test:22";

fn order(act: Act, from: &Link, items: &[&str], to: Option<(&Link, &str)>) -> Arc<Job> {
    let order = Order {
        act,
        from: from.clone(),
        items: items.iter().map(|item| item.as_bytes().to_vec()).collect(),
        files: HashSet::new(),
        to: to.map(|(link, into)| (link.clone(), into.as_bytes().to_vec())),
    };
    Job::new(order, || {})
}

/// Runs it, with these answers one after the other.
fn run(job: &Arc<Job>, answers: &[(Answer, bool)]) -> usize {
    let asked = AtomicUsize::new(0);
    std::thread::scope(|scope| {
        let worker = scope.spawn(|| job.run());
        while !worker.is_finished() {
            let waits = {
                let state = job.state();
                let waits = state.clash.is_some() && state.answer.is_none();
                waits.then_some(state.asked)
            };
            if let Some(number) = waits {
                match answers.get(asked.fetch_add(1, Ordering::SeqCst)) {
                    Some((answer, all)) => assert!(job.answer(number, *answer, *all)),
                    None => job.stop(),
                }
            }
            std::thread::yield_now();
        }
    });
    asked.into_inner()
}

fn faults(job: &Job) -> Vec<String> {
    job.state().faults.clone()
}

#[test]
fn a_folder_comes_down_whole_and_under_its_own_names_only_at_the_end() {
    let far = Tree::new(&["/a/", "/a/b/", "/a/b/c.txt", "/a/d.txt", "/a/empty/"]);
    let here = Tree::new(&["/in/"]);
    let job = order(
        Act::Copy,
        &far.link(FAR),
        &["/a"],
        Some((&here.link("x://"), "/in")),
    );
    run(&job, &[]);
    assert_eq!(job.state().end, Some(End::Done));
    assert_eq!(faults(&job), [""; 0]);
    assert_eq!(
        here.paths(),
        [
            "/in",
            "/in/a",
            "/in/a/b",
            "/in/a/b/c.txt",
            "/in/a/d.txt",
            "/in/a/empty"
        ]
    );
    assert_eq!(here.file("/in/a/b/c.txt").unwrap(), b"/a/b/c.txt");
    assert!(
        here.get()
            .asked
            .contains(&"write /in/a/d.txt.xiu-part".into())
    );
    assert!(!here.get().asked.contains(&"write /in/a/d.txt".into()));
    assert_eq!(job.state().total, Some(18));
    assert_eq!(job.state().done, 18);
    assert_eq!(far.paths().len(), 5, "a copy takes nothing away");
}

#[test]
fn no_name_of_a_server_leaves_the_folder_that_was_chosen() {
    let far = Tree::new(&["/a/", "/a/ok.txt", "/etc.txt"]);
    let lie = |name: &str| Entry {
        name: name.into(),
        kind: Kind::File,
        size: Some(1),
        time: None,
        rights: None,
        hidden: false,
    };
    far.get().lies = ["..", "../../etc.txt", "/etc.txt", "x\ny"]
        .map(lie)
        .to_vec();
    let here = Tree::new(&["/in/"]);
    let to = here.link("x://");
    let job = order(Act::Copy, &far.link(FAR), &["/a"], Some((&to, "/in")));
    run(&job, &[]);
    assert_eq!(here.paths(), ["/in", "/in/a", "/in/a/ok.txt"]);
    assert_eq!(faults(&job).len(), 4);

    // Nor is anything above deleted for a list that says so.
    let job = order(Act::Delete, &far.link(FAR), &["/a"], None);
    run(&job, &[]);
    assert_eq!(far.paths(), ["/a", "/etc.txt"]);
    let asked = far.get().asked.clone();
    // Such a path is not even asked for.
    assert!(!asked.iter().any(|a| a.contains("..")), "{asked:?}");
}

#[test]
fn what_somebody_wrote_during_a_move_stays() {
    let tree = Tree::new(&["/f"]);
    let there = tree.clone();
    let odd = Odd {
        tree: tree.clone(),
        reads: Box::new(move || there.get().time = 9),
        lists: usize::MAX,
        size: None,
    };
    let here = Tree::new(&["/in/"]);
    let to = here.link("x://");
    let far = Link::new(Box::new(odd), FAR);
    let job = order(Act::Move, &far, &["/f"], Some((&to, "/in")));
    run(&job, &[]);
    assert_eq!(tree.paths(), ["/f"]);
    assert_eq!(here.paths(), ["/in", "/in/f"]);
    assert_eq!(faults(&job).len(), 1);
}

#[test]
fn links_are_not_followed_and_a_link_is_deleted_itself() {
    let far = Tree::new(&["/a/", "/a/l -> ", "/a/f"]);
    let here = Tree::new(&["/in/"]);
    let job = order(
        Act::Copy,
        &far.link(FAR),
        &["/a"],
        Some((&here.link("x://"), "/in")),
    );
    run(&job, &[]);
    assert_eq!(here.paths(), ["/in", "/in/a", "/in/a/f"]);
    assert_eq!(faults(&job), ["l: a link is not copied"]);
    let job = order(Act::Delete, &far.link(FAR), &["/a"], None);
    run(&job, &[]);
    assert_eq!(far.paths(), [""; 0]);
    assert!(!far.get().asked.contains(&"list /a/l".into()));
}

#[test]
fn nothing_is_written_over_without_an_answer() {
    let make = || {
        let from = Tree::new(&["/n/", "/n/a.txt", "/n/b.txt"]);
        let here = Tree::new(&["/in/"]);
        here.put("/in/a.txt", b"old a");
        here.put("/in/b.txt", b"old b");
        (from, here)
    };
    let both = ["/n/a.txt", "/n/b.txt"];
    let go = |(from, here): &(Tree, Tree), answers: &[(Answer, bool)]| {
        let job = order(
            Act::Copy,
            &from.link(FAR),
            &both,
            Some((&here.link("x://"), "/in")),
        );
        let asked = run(&job, answers);
        (asked, job.state().end.clone().unwrap())
    };
    let trees = make();
    assert_eq!(go(&trees, &[(Answer::Skip, true)]), (1, End::Done));
    assert_eq!(trees.1.file("/in/a.txt").unwrap(), b"old a");
    assert_eq!(trees.1.paths().len(), 3);

    let trees = make();
    assert_eq!(
        go(&trees, &[(Answer::Both, false), (Answer::Replace, false)]),
        (2, End::Done)
    );
    assert_eq!(
        trees.1.paths(),
        ["/in", "/in/a (2).txt", "/in/a.txt", "/in/b.txt"]
    );
    assert_eq!(trees.1.file("/in/a.txt").unwrap(), b"old a");
    assert_eq!(trees.1.file("/in/b.txt").unwrap(), b"/n/b.txt");

    let trees = make();
    assert_eq!(go(&trees, &[(Answer::Stop, false)]), (1, End::Stopped));
    assert_eq!(trees.1.file("/in/b.txt").unwrap(), b"old b");
}

#[test]
fn a_folder_is_merged_and_never_replaced() {
    let from = Tree::new(&["/a/", "/a/new", "/a/same"]);
    let here = Tree::new(&["/in/", "/in/a/", "/in/a/own"]);
    here.put("/in/a/same", b"old");
    let job = order(
        Act::Copy,
        &from.link(FAR),
        &["/a"],
        Some((&here.link("x://"), "/in")),
    );
    let asked = run(&job, &[(Answer::Merge, true), (Answer::Skip, false)]);
    assert_eq!(asked, 2);
    assert_eq!(
        here.paths(),
        ["/in", "/in/a", "/in/a/new", "/in/a/own", "/in/a/same"]
    );
    assert_eq!(here.file("/in/a/same").unwrap(), b"old");
    let folder = |name: &str| Entry {
        name: name.into(),
        kind: Kind::Folder,
        size: None,
        time: None,
        rights: None,
        hidden: false,
    };
    let clash = Clash {
        new: folder("a"),
        there: folder("a"),
    };
    assert_eq!(clash.answers()[0], Answer::Merge);
    assert!(!clash.answers().contains(&Answer::Replace));
}

#[test]
fn a_link_in_the_way_is_no_folder_to_write_through() {
    let from = Tree::new(&["/a/", "/a/f"]);
    let here = Tree::new(&["/in/", "/in/a -> "]);
    let job = order(
        Act::Copy,
        &from.link(FAR),
        &["/a"],
        Some((&here.link("x://"), "/in")),
    );
    run(&job, &[(Answer::Skip, false)]);
    assert_eq!(here.paths(), ["/in", "/in/a"]);
}

#[test]
fn on_one_disk_things_move_by_their_name_and_elsewhere_after_a_whole_copy() {
    let tree = Tree::new(&["/a/", "/a/f", "/b/", "/disk/"]);
    tree.get().disk = Some(b"/disk".to_vec());
    let link = tree.link("");
    let job = order(Act::Move, &link, &["/a"], Some((&link, "/b")));
    run(&job, &[]);
    assert_eq!(tree.paths(), ["/b", "/b/a", "/b/a/f", "/disk"]);
    assert_eq!(tree.get().written, 0);
    assert_eq!(job.state().made, [(b"/b/a".to_vec(), Some(b"/a".to_vec()))]);
    let job = order(Act::Move, &link, &["/b/a"], Some((&link, "/disk")));
    run(&job, &[]);
    assert_eq!(tree.paths(), ["/b", "/disk", "/disk/a", "/disk/a/f"]);
    assert!(tree.get().written > 0);
}

#[test]
fn what_did_not_arrive_whole_stays_where_it_was() {
    let far = Tree::new(&["/a/", "/a/f", "/a/l -> "]);
    let here = Tree::new(&["/in/"]);
    let to = here.link("x://");
    far.get().short = Some(2);
    let job = order(Act::Move, &far.link(FAR), &["/a"], Some((&to, "/in")));
    run(&job, &[]);
    assert_eq!(far.paths(), ["/a", "/a/f", "/a/l"]);
    assert_eq!(here.paths(), ["/in", "/in/a"], "no half file is left");
    assert_eq!(
        faults(&job),
        ["f: it ended early", "l: a link is not copied"]
    );

    // A link stays, and so does the folder that it is in.
    far.get().short = None;
    let job = order(Act::Move, &far.link(FAR), &["/a"], Some((&to, "/in")));
    run(&job, &[(Answer::Merge, false)]);
    assert_eq!(far.paths(), ["/a", "/a/l"]);
}

#[test]
fn a_folder_does_not_go_into_itself_and_a_file_not_onto_itself() {
    let tree = Tree::new(&["/a/", "/a/b/", "/f"]);
    let link = tree.link("");
    // By another connection to the same computer as well.
    for other in [link.clone(), tree.link("")] {
        for act in [Act::Copy, Act::Move] {
            let job = order(act, &link, &["/a"], Some((&other, "/a/b")));
            run(&job, &[]);
            assert_eq!(faults(&job), ["a: a folder cannot go into itself"]);
            assert_eq!(tree.paths(), ["/a", "/a/b", "/f"]);
        }
    }
    let job = order(Act::Move, &link, &["/f"], Some((&link, "/")));
    run(&job, &[]);
    assert_eq!(tree.file("/f").unwrap(), b"/f");
    let job = order(Act::Copy, &link, &["/f"], Some((&link, "/")));
    run(&job, &[]);
    assert_eq!(tree.paths(), ["/a", "/a/b", "/f", "/f (2)"]);
}

#[test]
fn after_a_lost_connection_it_goes_on_where_it_was() {
    let far = Tree::new(&["/in/"]);
    let here = Tree::new(&[]);
    let big: Vec<u8> = (0..PIECE * 4).map(|n| (n % 251) as u8).collect();
    here.put("/big", &big);
    here.put("/small", b"small");
    far.get().breaks = Some(PIECE * 2);
    let to = far.link(FAR);
    let job = order(
        Act::Copy,
        &here.link(""),
        &["/big", "/small"],
        Some((&to, "/in")),
    );
    run(&job, &[]);
    assert!(matches!(job.state().end, Some(End::Lost(_))));
    assert_eq!(far.paths(), ["/in", "/in/big.xiu-part"]);
    {
        let mut inside = far.get();
        (inside.breaks, inside.broken, inside.written) = (None, false, 0);
    }
    job.go_on(Some(&far.link(FAR)));
    let limit = Instant::now() + Duration::from_secs(10);
    while job.state().end.is_none() {
        assert!(Instant::now() < limit, "it did not go on");
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(job.state().end, Some(End::Done));
    assert_eq!(far.file("/in/big").unwrap(), big);
    assert_eq!(far.get().written, PIECE * 2 + 5, "only what was missing");
    assert_eq!(far.paths(), ["/in", "/in/big", "/in/small"]);
}

#[test]
fn a_file_that_is_another_one_now_begins_anew_and_a_strange_part_is_left_alone() {
    let far = Tree::new(&["/in/"]);
    far.put("/in/f.xiu-part", b"somebody's");
    let here = Tree::new(&[]);
    here.put("/f", &vec![1; PIECE * 3]);
    far.get().breaks = Some(PIECE);
    let job = order(
        Act::Copy,
        &here.link(""),
        &["/f"],
        Some((&far.link(FAR), "/in")),
    );
    run(&job, &[]);
    far.get().breaks = None;
    far.get().broken = false;
    here.put("/f", &vec![2; PIECE * 3]);
    here.get().time = 7;
    *job.state() = State::default();
    run(&job, &[]);
    assert_eq!(far.file("/in/f").unwrap(), vec![2; PIECE * 3]);
    assert_eq!(far.file("/in/f.xiu-part").unwrap(), b"somebody's");
}

#[test]
fn stopped_and_forgotten_it_leaves_nothing_behind() {
    let far = Tree::new(&["/in/"]);
    let here = Tree::new(&[]);
    here.put("/f", &vec![1; PIECE * 3]);
    far.get().breaks = Some(PIECE);
    let job = order(
        Act::Copy,
        &here.link(""),
        &["/f"],
        Some((&far.link(FAR), "/in")),
    );
    run(&job, &[]);
    far.get().broken = false;
    assert_eq!(far.paths().len(), 2);
    job.forget();
    assert_eq!(far.paths(), ["/in"]);
}

#[test]
fn an_answer_is_only_for_the_question_that_it_was_given_to() {
    let tree = Tree::new(&["/n/", "/n/a", "/n/b", "/in/", "/in/a", "/in/b"]);
    let link = tree.link("");
    let job = order(Act::Copy, &link, &["/n/a", "/n/b"], Some((&link, "/in")));
    std::thread::scope(|scope| {
        let worker = scope.spawn(|| job.run());
        let limit = Instant::now() + Duration::from_secs(10);
        let until = |number: u64| {
            while job.state().asked < number {
                assert!(Instant::now() < limit);
                std::thread::yield_now();
            }
        };
        until(1);
        assert!(job.answer(1, Answer::Skip, false));
        until(2);
        // The second click of two.
        let late = job.answer(1, Answer::Replace, false);
        job.answer(2, Answer::Skip, false);
        assert!(!late);
        worker.join().unwrap();
    });
    assert_eq!(tree.file("/in/b").unwrap(), b"/in/b");
}

#[test]
fn a_yes_to_a_file_is_none_to_a_folder() {
    let far = Tree::new(&["/f/", "/f/in", "/g"]);
    let here = Tree::new(&["/in/"]);
    let to = here.link("x://");
    for (act, to) in [(Act::Copy, Some((&to, "/in"))), (Act::Delete, None)] {
        let job = order(act, &far.link(FAR), &["/f"], to);
        job.order().files.insert(b"/f".to_vec());
        run(&job, &[]);
        assert_eq!(faults(&job), ["f: it was a file and is a folder now"]);
    }
    assert_eq!(far.paths().len(), 3);
    assert_eq!(here.paths(), ["/in"]);
}

/// A tree in which something happens when a file is read, or whose lists have no end.
struct Odd {
    tree: Tree,
    reads: Box<dyn FnMut() + Send>,
    /// So many of them have one before.
    lists: usize,
    size: Option<u64>,
}

impl Source for Odd {
    fn first(&mut self) -> Done<Vec<u8>> {
        self.tree.first()
    }
    fn list(&mut self, p: &[u8], each: &mut dyn FnMut(Vec<Entry>) -> bool) -> Done<()> {
        if self.lists > 0 {
            self.lists -= 1;
            return self.tree.list(p, each);
        }
        while each(Vec::new()) {}
        Ok(())
    }
    fn facts(&mut self, path: &[u8]) -> Done<Entry> {
        let facts = self.tree.facts(path)?;
        let size = self.size.or(facts.size);
        Ok(Entry { size, ..facts })
    }
    fn read(&mut self, path: &[u8], at: u64, most: usize) -> Done<Vec<u8>> {
        (self.reads)();
        self.tree.read(path, at, most)
    }
    fn make_file(&mut self, path: &[u8]) -> Done<()> {
        self.tree.make_file(path)
    }
    fn write(&mut self, path: &[u8], at: u64, bytes: &[u8]) -> Done<()> {
        self.tree.write(path, at, bytes)
    }
    fn close(&mut self) -> Done<()> {
        Ok(())
    }
    fn make_folder(&mut self, path: &[u8]) -> Done<()> {
        self.tree.make_folder(path)
    }
    fn rename(&mut self, from: &[u8], to: &[u8]) -> Done<()> {
        self.tree.rename(from, to)
    }
    fn delete(&mut self, path: &[u8], folder: bool) -> Done<()> {
        self.tree.delete(path, folder)
    }
}

#[test]
fn what_changed_there_after_the_yes_is_not_written_over() {
    let here = Tree::new(&["/in/", "/in/f"]);
    let there = here.clone();
    let odd = Odd {
        tree: Tree::new(&["/f"]),
        reads: Box::new(move || there.put("/in/f", b"somebody's new work")),
        lists: usize::MAX,
        size: None,
    };
    let far = Link::new(Box::new(odd), FAR);
    let to = here.link("x://");
    let job = order(Act::Copy, &far, &["/f"], Some((&to, "/in")));
    assert_eq!(run(&job, &[(Answer::Replace, false)]), 1);
    assert_eq!(here.file("/in/f").unwrap(), b"somebody's new work");
    assert_eq!(here.file("/in/f (2)").unwrap(), b"/f");
    assert_eq!(here.paths().len(), 3);
    assert_eq!(faults(&job).len(), 1);
}

#[test]
fn a_list_without_an_end_ends_with_a_stop() {
    // While it is counted, and when it is done.
    for (act, lists) in [(Act::Delete, 0), (Act::Delete, 1), (Act::Copy, 1)] {
        let odd = Odd {
            tree: Tree::new(&["/a/"]),
            reads: Box::new(|| ()),
            lists,
            size: None,
        };
        let here = Tree::new(&["/in/"]);
        let to = here.link("x://");
        let far = Link::new(Box::new(odd), FAR);
        let to = (act == Act::Copy).then_some((&to, "/in"));
        let job = order(act, &far, &["/a"], to);
        std::thread::scope(|scope| {
            let worker = scope.spawn(|| job.run());
            std::thread::sleep(Duration::from_millis(20));
            job.stop();
            worker.join().unwrap();
        });
        assert_eq!(job.state().end, Some(End::Stopped));
    }
}

#[test]
fn a_link_that_a_server_calls_a_folder_goes_and_not_what_is_behind_it() {
    // As a server without a word for links has it: a folder in the list, and a file when it is deleted.
    struct Calls(Tree);
    impl Source for Calls {
        fn first(&mut self) -> Done<Vec<u8>> {
            self.0.first()
        }
        fn list(&mut self, _: &[u8], each: &mut dyn FnMut(Vec<Entry>) -> bool) -> Done<()> {
            self.0.list(b"/real", each)
        }
        fn facts(&mut self, path: &[u8]) -> Done<Entry> {
            let facts = self.0.facts(path)?;
            Ok(Entry {
                kind: Kind::Folder,
                ..facts
            })
        }
        fn read(&mut self, _: &[u8], _: u64, _: usize) -> Done<Vec<u8>> {
            unreachable!()
        }
        fn make_file(&mut self, _: &[u8]) -> Done<()> {
            unreachable!()
        }
        fn write(&mut self, _: &[u8], _: u64, _: &[u8]) -> Done<()> {
            unreachable!()
        }
        fn close(&mut self) -> Done<()> {
            Ok(())
        }
        fn make_folder(&mut self, _: &[u8]) -> Done<()> {
            unreachable!()
        }
        fn rename(&mut self, _: &[u8], _: &[u8]) -> Done<()> {
            unreachable!()
        }
        fn delete(&mut self, path: &[u8], folder: bool) -> Done<()> {
            self.0.delete(path, folder)
        }
    }
    let tree = Tree::new(&["/real/", "/real/f", "/l -> "]);
    let far = Link::new(Box::new(Calls(tree.clone())), "ftp://example.test");
    let job = order(Act::Delete, &far, &["/l"], None);
    run(&job, &[]);
    assert_eq!(tree.paths(), ["/real", "/real/f"]);
}

#[test]
fn no_more_comes_than_a_server_said() {
    struct Endless(Tree);
    impl Source for Endless {
        fn first(&mut self) -> Done<Vec<u8>> {
            self.0.first()
        }
        fn list(&mut self, p: &[u8], each: &mut dyn FnMut(Vec<Entry>) -> bool) -> Done<()> {
            self.0.list(p, each)
        }
        fn facts(&mut self, path: &[u8]) -> Done<Entry> {
            self.0.facts(path)
        }
        fn read(&mut self, _: &[u8], _: u64, _: usize) -> Done<Vec<u8>> {
            Ok(vec![b'x'; PIECE])
        }
        fn make_file(&mut self, _: &[u8]) -> Done<()> {
            unreachable!()
        }
        fn write(&mut self, _: &[u8], _: u64, _: &[u8]) -> Done<()> {
            unreachable!()
        }
        fn close(&mut self) -> Done<()> {
            Ok(())
        }
        fn make_folder(&mut self, _: &[u8]) -> Done<()> {
            unreachable!()
        }
        fn rename(&mut self, _: &[u8], _: &[u8]) -> Done<()> {
            unreachable!()
        }
        fn delete(&mut self, _: &[u8], _: bool) -> Done<()> {
            unreachable!()
        }
    }
    let far = Link::new(Box::new(Endless(Tree::new(&["/five5"]))), FAR);
    let here = Tree::new(&["/in/"]);
    let job = order(
        Act::Copy,
        &far,
        &["/five5"],
        Some((&here.link("x://"), "/in")),
    );
    run(&job, &[]);
    assert_eq!(here.file("/in/five5").unwrap(), b"xxxxxx");
    // And where it does not say how much, there is an end all the same.
    let work = Work {
        job: &job,
        act: Act::Copy,
        from: far,
        to: Some(here.link("x://")),
        since: Instant::now(),
        told: std::cell::Cell::new(Instant::now()),
    };
    let poured = work.pour(b"/five5", None, b"/in/none", &mut UNSAID.clone());
    let fault = poured.ok().unwrap().unwrap_err();
    assert!(fault.words.contains("no end"), "{}", fault.words);
}

#[test]
fn replacing_puts_the_old_one_back_when_the_new_one_cannot_take_its_place() {
    let tree = Tree::new(&["/in/"]);
    tree.put("/in/f", b"old");
    let link = tree.link("");
    let job = order(Act::Copy, &link, &[], Some((&link, "/in")));
    let work = Work {
        job: &job,
        act: Act::Copy,
        from: link.clone(),
        to: Some(link),
        since: Instant::now(),
        told: std::cell::Cell::new(Instant::now()),
    };
    assert!(work.put(b"/in/gone", b"/in/f", true).is_err());
    assert_eq!(tree.paths(), ["/in", "/in/f"]);
    assert_eq!(tree.get().nodes[&b"/in/f"[..]], Node::File(b"old".to_vec()));
}
