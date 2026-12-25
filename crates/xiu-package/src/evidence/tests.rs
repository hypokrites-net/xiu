use super::*;
use crate::manifest::{Entry, Mode, program_file};
use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicUsize, Ordering},
};

const COMMIT: &str = "1111111111111111111111111111111111111111";
const NEWER: &str = "2222222222222222222222222222222222222222";
const BUILD: &str = "1.0.0.417";
const TIME: &str = "2028-02-29T18:30:00Z";
const PASS: &str = "running 1 test\ntest report::complete ... ok\ntest result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s";
const PAGE: &str = "running 1 test\ntest page::page_set::frozen_page_set ... ok\ntest result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 641 filtered out; finished in 0.50s";
const BAD: &str = "running 1 test\ntest report::complete ... FAILED\ntest result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s\nerror: 1 target failed";

fn capture(system: System, commit: &str, item: &str, body: &str, exit: u8) -> String {
    format!(
        "xiu-evidence-output 1\ncommit {commit}\nsystem {}\nbuild {BUILD}\nitem {item}\n\n{body}\nxiu-evidence-exit {exit}\n",
        system.name()
    )
}

fn import(capture: &str, item: &str) -> Result<Record> {
    output::capture(
        capture.as_bytes(),
        COMMIT,
        item,
        TIME,
        "fixture runner",
        None,
        &requirements(),
    )
}

fn perf() -> String {
    ["echo", "echo-busy", "fullscreen", "dense", "search", "switch", "resize"]
        .map(|name| format!("PASS {name} (3 runs) prepared us p50=11.00 p95=13.05 p99=16.96  22075.42 frames/s  max queue=4 B  400 B parsed  limits p95 <= 60 us, frames/s >= 16000"))
        .join("\n")
}

fn body(kind: Kind) -> String {
    match kind {
        Kind::Tests => PASS.into(),
        Kind::Clippy => {
            "    Finished `dev` profile [unoptimized + debuginfo] target(s) in 1.20s".into()
        }
        Kind::Performance => perf(),
        Kind::PageSet => PAGE.into(),
        Kind::Installer | Kind::CheckByHand => "observed: fixture matched its expectation".into(),
    }
}

struct Temp(PathBuf);

impl Temp {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = PathBuf::from(format!(
            ".xiu-evidence-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn manifest_bytes(system: System, build: &str) -> Vec<u8> {
    let mode = Mode::Desktop;
    let mut entries: Vec<_> = mode
        .programs(system)
        .iter()
        .map(|program| Entry::of(&program_file(program, system), b"example program", true))
        .collect();
    entries.push(Entry::of(FLAT.notices, b"example notices", false));
    Manifest::new(
        Version::parse(build).unwrap(),
        system,
        mode,
        Vec::new(),
        entries,
    )
    .bytes()
}

#[test]
fn written_records_cover_all_kinds_and_both_manifests_without_mutation() {
    let temp = Temp::new();
    let folder = temp.0.join("records");
    fs::create_dir(&folder).unwrap();
    let linux = temp.0.join("linux.json");
    let windows = temp.0.join("windows.json");
    fs::write(&linux, manifest_bytes(System::Linux, BUILD)).unwrap();
    fs::write(&windows, manifest_bytes(System::Windows, BUILD)).unwrap();
    let capture_file = temp.0.join("capture.txt");
    let list = requirements();
    for system in System::ALL {
        for requirement in list.iter().filter(|r| r.applies(system)) {
            fs::write(
                &capture_file,
                capture(system, COMMIT, requirement.id, &body(requirement.kind), 0),
            )
            .unwrap();
            let args = [
                "add",
                folder.to_str().unwrap(),
                COMMIT,
                requirement.id,
                TIME,
                "fixture runner",
                capture_file.to_str().unwrap(),
            ];
            assert!(command(&args).unwrap().proven);
            assert!(command(&args).is_err());
        }
    }
    let snapshot = || {
        fs::read_dir(&folder)
            .unwrap()
            .map(|f| {
                let path = f.unwrap().path();
                (
                    path.file_name().unwrap().to_owned(),
                    fs::read(path).unwrap(),
                )
            })
            .collect::<std::collections::BTreeMap<_, _>>()
    };
    let before = snapshot();
    let args = [
        "check",
        folder.to_str().unwrap(),
        COMMIT,
        linux.to_str().unwrap(),
        windows.to_str().unwrap(),
    ];
    let report = command(&args).unwrap();
    assert!(report.proven, "{}", report.text);
    let expected = list
        .iter()
        .map(|r| System::ALL.into_iter().filter(|&s| r.applies(s)).count())
        .sum::<usize>();
    assert_eq!(report.text.lines().count(), expected);
    assert_eq!(report.text, command(&args).unwrap().text);
    assert_eq!(snapshot(), before);
    assert!(!report.text.contains("fixture runner"));

    fs::write(&windows, manifest_bytes(System::Windows, "1.0.0.418")).unwrap();
    let report = command(&args).unwrap();
    assert!(!report.proven);
    assert!(
        report
            .text
            .contains("windows-x86_64 tests: missing (other build)")
    );
    fs::write(&windows, manifest_bytes(System::Linux, BUILD)).unwrap();
    let report = command(&args).unwrap();
    assert!(
        report
            .text
            .contains("windows-x86_64 manifest: invalid or unreadable")
    );
    assert!(
        report
            .text
            .contains("windows-x86_64 tests: missing (manifest required)")
    );
    assert!(report.text.contains("linux-x86_64 tests: proven"));

    fs::write(folder.join("private-name.evidence"), [0xff, b'\n']).unwrap();
    let report = command(&args).unwrap();
    assert!(report.text.starts_with("Invalid evidence records: 1\n"));
    assert!(!report.text.contains("private-name"));

    // With everything else proven, a record that cannot be read blocks on its own.
    fs::write(&windows, manifest_bytes(System::Windows, BUILD)).unwrap();
    let report = command(&args).unwrap();
    assert_eq!(report.text.lines().count(), expected + 1);
    assert_eq!(report.text.matches(": proven\n").count(), expected);
    assert!(!report.proven);
}

#[test]
fn refusals_cover_bad_bytes_empty_truncated_foreign_and_unfinished_runs() {
    let good = capture(System::Linux, COMMIT, "tests", PASS, 0);
    assert!(import(&good.replace('\n', "\r\n"), "tests").is_ok());
    for bad in [
        String::new(),
        capture(System::Linux, COMMIT, "tests", "", 0),
        good.trim_end().into(),
        good.lines().take(9).collect::<Vec<_>>().join("\n") + "\n",
        good.replace("running 1 test", "running 2 tests"),
        good.replace(
            "xiu-evidence-exit",
            "   Doc-tests xiu_package\nxiu-evidence-exit",
        ),
        good.replace("0 failed", "1 failed"),
        good.replace("test report::complete ... ok\n", ""),
        good.replace("xiu-evidence-exit 0", "xiu-evidence-exit 101"),
        good.replace("item tests", "item clippy"),
        good.replace("1.0.0.417", "1.0.1.417"),
        good.replace("system linux-x86_64", "system other"),
        capture(
            System::Linux,
            COMMIT,
            "windows-install",
            "observed: fixed",
            0,
        ),
    ] {
        assert!(import(&bad, "tests").is_err(), "{bad}");
    }
    assert!(
        import(&good.replace(COMMIT, NEWER), "tests")
            .unwrap_err()
            .to_string()
            .contains("another commit")
    );
    assert!(
        output::capture(
            &[0xff, b'\n'],
            COMMIT,
            "tests",
            TIME,
            "ci",
            None,
            &requirements()
        )
        .is_err()
    );
    for (time, source, exception) in [
        ("2027-02-29T18:30:00Z", "ci", None),
        (TIME, "", None),
        (
            TIME,
            "ci",
            Some(Exception {
                name: "".into(),
                reason: "reviewed".into(),
            }),
        ),
        (
            TIME,
            "ci",
            Some(Exception {
                name: "reviewer".into(),
                reason: "".into(),
            }),
        ),
    ] {
        assert!(
            output::capture(
                good.as_bytes(),
                COMMIT,
                "tests",
                time,
                source,
                exception,
                &requirements()
            )
            .is_err()
        );
    }
    let record = import(&good, "tests").unwrap();
    let mut bytes = record.bytes();
    bytes.pop();
    assert!(Record::read(&bytes, &requirements()).is_err());
    assert!(Record::read(&record.bytes(), &requirements()).is_ok());
}

#[test]
fn status_uses_failed_and_ignored_names_and_named_skips() {
    let list = requirements();
    let tests = list.iter().find(|r| r.id == "tests").unwrap();
    let ignored = PASS
        .replace("running 1 test", "running 2 tests")
        .replace(
            "test result:",
            "test reflow::tests::measure_history_resize ... ignored, release CPU timing\ntest result:",
        )
        .replace("0 ignored", "1 ignored");
    let record = import(
        &capture(System::Linux, COMMIT, "tests", &ignored, 0),
        "tests",
    )
    .unwrap();
    let Detail::CargoTests { counts } = &record.detail else {
        panic!()
    };
    assert_eq!(
        counts.ignored_names,
        ["reflow::tests::measure_history_resize"]
    );
    assert!(record.status(tests) == Status::Proven);
    let unlisted = ignored.replace(
        "reflow::tests::measure_history_resize",
        "reflow::tests::measure_history_resize_extra",
    );
    let record = import(
        &capture(System::Linux, COMMIT, "tests", &unlisted, 0),
        "tests",
    )
    .unwrap();
    assert!(record.status(tests) == Status::Missing);
    let record = import(&capture(System::Linux, COMMIT, "tests", BAD, 101), "tests").unwrap();
    let Detail::CargoTests { counts } = &record.detail else {
        panic!()
    };
    assert_eq!(counts.failed_names, ["report::complete"]);
    assert!(record.status(tests) == Status::Failed);

    let page = list.iter().find(|r| r.id == "page-set").unwrap();
    let pixels =
        format!("{PAGE}\nSkipping page-set pixels: no graphics adapter; checking display lists");
    let record = import(
        &capture(System::Linux, COMMIT, "page-set", &pixels, 0),
        "page-set",
    )
    .unwrap();
    assert!(record.skipped.contains("page-set-pixels"));
    assert!(record.status(page) == Status::Missing);
    assert!(
        import(
            &capture(System::Linux, COMMIT, "page-set", PASS, 0),
            "page-set"
        )
        .is_err()
    );

    let filtered = PASS.replace("0 filtered out", "1 filtered out");
    let record = import(
        &capture(System::Linux, COMMIT, "tests", &filtered, 0),
        "tests",
    )
    .unwrap();
    assert!(record.status(tests) == Status::Missing);
}

#[test]
fn the_gate_reports_stale_conflicting_and_excepted_records_independent_of_order() {
    let temp = Temp::new();
    let folder = temp.0.join("records");
    fs::create_dir(&folder).unwrap();
    let linux = temp.0.join("linux.json");
    let windows = temp.0.join("windows.json");
    fs::write(&linux, manifest_bytes(System::Linux, BUILD)).unwrap();
    fs::write(&windows, manifest_bytes(System::Windows, BUILD)).unwrap();
    let args = [
        "check",
        folder.to_str().unwrap(),
        COMMIT,
        linux.to_str().unwrap(),
        windows.to_str().unwrap(),
    ];
    let mut old = import(&capture(System::Linux, COMMIT, "tests", PASS, 0), "tests").unwrap();
    old.commit = NEWER.into();
    old.exception = Some(Exception {
        name: "a reviewer".into(),
        reason: "the known drift of one row".into(),
    });
    let pass = import(&capture(System::Windows, COMMIT, "tests", PASS, 0), "tests").unwrap();
    let fail = import(
        &capture(System::Windows, COMMIT, "tests", BAD, 101),
        "tests",
    )
    .unwrap();
    let paths = ["a.evidence", "b.evidence", "c.evidence"].map(|name| folder.join(name));
    for (path, record) in paths.iter().zip([&old, &pass, &fail]) {
        fs::write(path, record.bytes()).unwrap();
    }
    let report = command(&args).unwrap();
    assert!(!report.proven);
    assert!(
        report
            .text
            .contains("linux-x86_64 tests: old (other commit)\n  exception by a reviewer: the known drift of one row\n")
    );
    assert!(
        report
            .text
            .contains("windows-x86_64 tests: failed (records disagree)")
    );
    assert!(!report.text.contains("fixture runner"));
    fs::write(&paths[1], fail.bytes()).unwrap();
    fs::write(&paths[2], pass.bytes()).unwrap();
    assert_eq!(report.text, command(&args).unwrap().text);
}

#[test]
fn performance_and_clippy_need_their_own_terminal_results() {
    let table = perf();
    let failed = format!(
        "liminal-xiu: {}",
        table.replace("PASS resize", "FAIL resize")
    );
    let record = import(
        &capture(System::Linux, COMMIT, "performance", &failed, 1),
        "performance",
    )
    .unwrap();
    assert_eq!(record.result, Outcome::Failed);
    let Detail::Performance { report } = record.detail else {
        panic!()
    };
    assert_eq!(report.len(), 7);
    for text in [
        table.lines().take(6).collect::<Vec<_>>().join("\n"),
        table.replace("(3 runs)", "(2 runs)"),
        failed,
    ] {
        assert!(
            import(
                &capture(System::Linux, COMMIT, "performance", &text, 0),
                "performance"
            )
            .is_err()
        );
    }
    let failed = "error: could not compile `xiu-package` (lib) due to 1 previous error";
    assert_eq!(
        import(
            &capture(System::Linux, COMMIT, "clippy", failed, 101),
            "clippy"
        )
        .unwrap()
        .result,
        Outcome::Failed
    );
    assert!(
        import(
            &capture(System::Linux, COMMIT, "clippy", "Checking xiu-package", 0),
            "clippy"
        )
        .is_err()
    );
}

#[test]
fn reads_and_directory_walks_stay_within_limits() {
    let temp = Temp::new();
    let file = temp.0.join("sample.evidence");
    fs::write(&file, b"abc").unwrap();
    assert_eq!(input::read(&file, 3).unwrap(), b"abc");
    assert!(input::read(&file, 2).is_err());
    let folder = input::Folder::open(&temp.0).unwrap();
    assert!(folder.records(0).is_err());
    assert_eq!(folder.records(1).unwrap().len(), 1);
    assert!(input::read(&temp.0, 10).is_err());
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn linked_members_and_ancestors_are_refused() {
    use std::os::unix::fs::symlink;
    let temp = Temp::new();
    let dir = temp.0.join("dir");
    fs::create_dir(&dir).unwrap();
    let file = dir.join("sample.evidence");
    fs::write(&file, b"abc").unwrap();
    let alias = temp.0.join("file.evidence");
    symlink(&file, &alias).unwrap();
    assert!(input::read(&alias, 10).is_err());
    let alias = temp.0.join("folder");
    symlink(&dir, &alias).unwrap();
    assert!(input::Folder::open(&alias).is_err());
    assert!(input::read(&alias.join("sample.evidence"), 10).is_err());
}

#[cfg(windows)]
#[test]
fn junctions_are_refused_as_members_and_ancestors() {
    use crate::{disk::Disk, files::Files};
    let temp = Temp::new();
    let dir = temp.0.join("dir");
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("sample.evidence"), b"abc").unwrap();
    let mut disk = Disk::open(&temp.0).unwrap();
    disk.link("junction.evidence", "dir").unwrap();
    let alias = temp.0.join("junction.evidence");
    assert!(input::Folder::open(&alias).is_err());
    assert!(input::read(&alias.join("sample.evidence"), 10).is_err());
    assert!(input::read(&alias, 10).is_err());
}
