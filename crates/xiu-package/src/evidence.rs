//! Read saved observations. Captures identify the run before its output and close with its exit status.

use std::{collections::BTreeSet, fmt::Write as _, path::Path};

use serde::{Deserialize, Serialize};

use crate::{
    Refused, Result,
    manifest::{FLAT, Manifest, System},
    version::Version,
};

mod input;
mod output;
#[cfg(test)]
mod tests;

const REQUIREMENTS: &str = include_str!("evidence/REQUIREMENTS.md");
const RECORD_LIMIT: usize = 64 * 1024;
const CAPTURE_LIMIT: usize = 8 * 1024 * 1024;
const FILE_LIMIT: usize = 512;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
enum Kind {
    Tests,
    Clippy,
    Performance,
    PageSet,
    Installer,
    CheckByHand,
}

struct Requirement<'a> {
    id: &'a str,
    system: &'a str,
    kind: Kind,
    allowed: Vec<&'a str>,
}

impl Requirement<'_> {
    fn applies(&self, system: System) -> bool {
        self.system == "both" || self.system == system.name()
    }
}

fn requirements() -> Vec<Requirement<'static>> {
    let mut ids = BTreeSet::new();
    REQUIREMENTS
        .lines()
        .filter_map(|line| line.strip_prefix("| `"))
        .map(|line| {
            let columns: Vec<_> = line.split('|').map(str::trim).collect();
            assert_eq!(columns.len(), 6);
            let id = columns[0].strip_suffix('`').unwrap();
            assert!(key(id) && ids.insert(id));
            let system = columns[1];
            assert!(system == "both" || System::ALL.iter().any(|s| s.name() == system));
            let kind = match columns[2] {
                "tests" => Kind::Tests,
                "clippy" => Kind::Clippy,
                "performance" => Kind::Performance,
                "page-set" => Kind::PageSet,
                "installer" => Kind::Installer,
                "check-by-hand" => Kind::CheckByHand,
                _ => panic!("unknown evidence requirement kind"),
            };
            let allowed = columns[3].split_whitespace().collect();
            assert!(!columns[4].is_empty());
            Requirement {
                id,
                system,
                kind,
                allowed,
            }
        })
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum Outcome {
    Passed,
    Failed,
}

#[derive(Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Tests {
    passed: u32,
    failed: u32,
    ignored: u32,
    measured: u32,
    filtered: u32,
    failed_names: Vec<String>,
    ignored_names: Vec<String>,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case", deny_unknown_fields)]
enum Detail {
    CargoTests { counts: Tests },
    Clippy,
    Performance { report: Vec<String> },
    Observation { observed: String },
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Exception {
    name: String,
    reason: String,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    format: u8,
    item: String,
    kind: Kind,
    system: System,
    commit: String,
    build: String,
    time: String,
    result: Outcome,
    source: String,
    skipped: BTreeSet<String>,
    detail: Detail,
    exception: Option<Exception>,
}

fn valid_commit(commit: &str) -> bool {
    commit.len() == 40
        && commit
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

fn valid_time(time: &str) -> bool {
    let b = time.as_bytes();
    if b.len() != 20
        || !b.iter().enumerate().all(|(i, byte)| match i {
            4 | 7 => *byte == b'-',
            10 => *byte == b'T',
            13 | 16 => *byte == b':',
            19 => *byte == b'Z',
            _ => byte.is_ascii_digit(),
        })
    {
        return false;
    }
    let part = |from, to| time[from..to].parse::<u32>().unwrap();
    let year = part(0, 4);
    let days = match part(5, 7) {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) => 29,
        2 => 28,
        _ => return false,
    };
    year > 0
        && (1..=days).contains(&part(8, 10))
        && part(11, 13) < 24
        && part(14, 16) < 60
        && part(17, 19) < 60
}

fn key(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

fn note(value: &str, limit: usize) -> bool {
    !value.is_empty()
        && value.len() <= limit
        && value == value.trim()
        && !value.chars().any(char::is_control)
}

fn test_name(value: &str) -> bool {
    note(value, 512) && !value.starts_with(['/', '\\']) && !value.contains(":\\")
}

impl Record {
    fn bytes(&self) -> Vec<u8> {
        let mut bytes = serde_json::to_vec_pretty(self).expect("plain evidence data");
        bytes.push(b'\n');
        bytes
    }

    fn read(bytes: &[u8], list: &[Requirement<'_>]) -> Result<Self> {
        let bad = || Refused::one("invalid evidence record");
        let record: Self = serde_json::from_slice(bytes).map_err(|_| bad())?;
        if record.bytes() != bytes || !record.valid(list) {
            return Err(bad());
        }
        Ok(record)
    }

    fn valid(&self, list: &[Requirement<'_>]) -> bool {
        self.format == 1
            && list
                .iter()
                .any(|r| r.id == self.item && r.kind == self.kind && r.applies(self.system))
            && valid_commit(&self.commit)
            && Version::parse(&self.build).is_ok()
            && valid_time(&self.time)
            && note(&self.source, 128)
            && self
                .exception
                .as_ref()
                .is_none_or(|e| note(&e.name, 128) && note(&e.reason, 512))
            && self.skipped.iter().all(|skip| key(skip))
            && match (&self.kind, &self.detail) {
                (Kind::Tests | Kind::PageSet, Detail::CargoTests { counts }) => {
                    counts.failed_names.len() == counts.failed as usize
                        && counts.ignored_names.len() == counts.ignored as usize
                        && counts
                            .failed_names
                            .iter()
                            .chain(&counts.ignored_names)
                            .all(|n| test_name(n))
                        && counts.failed_names.is_sorted()
                        && counts.ignored_names.is_sorted()
                        && (counts.failed > 0) == (self.result == Outcome::Failed)
                        && (counts.passed > 0
                            || counts.failed > 0
                            || counts.ignored > 0
                            || counts.measured > 0)
                        && (self.kind == Kind::PageSet
                            || counts.filtered == 0
                            || self.skipped.contains("filtered-tests"))
                }
                (Kind::Clippy, Detail::Clippy) => true,
                (Kind::Performance, Detail::Performance { report }) => {
                    output::performance(report.iter().map(String::as_str)).ok() == Some(self.result)
                }
                (Kind::Installer | Kind::CheckByHand, Detail::Observation { observed }) => {
                    note(observed, 512)
                }
                _ => false,
            }
    }

    fn status(&self, requirement: &Requirement<'_>) -> Status {
        if self.result == Outcome::Failed {
            return Status::Failed;
        }
        let ignored = match &self.detail {
            Detail::CargoTests { counts } if counts.passed == 0 => return Status::Missing,
            Detail::CargoTests { counts } => counts.ignored_names.as_slice(),
            _ => &[],
        };
        if self
            .skipped
            .iter()
            .map(String::as_str)
            .chain(ignored.iter().map(String::as_str))
            .any(|skip| !requirement.allowed.contains(&skip))
        {
            Status::Missing
        } else {
            Status::Proven
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Status {
    Proven,
    Failed,
    Missing,
    Old,
}

impl Status {
    fn label(self) -> &'static str {
        match self {
            Self::Proven => "proven",
            Self::Failed => "failed",
            Self::Missing => "missing",
            Self::Old => "old (other commit)",
        }
    }
}

pub struct Report {
    pub text: String,
    pub proven: bool,
}

fn check(
    list: &[Requirement<'_>],
    commit: &str,
    versions: [Option<Version>; 2],
    records: &[Record],
    invalid: usize,
) -> Report {
    let mut report = Report {
        text: String::new(),
        proven: invalid == 0,
    };
    if invalid != 0 {
        writeln!(report.text, "Invalid evidence records: {invalid}").unwrap();
    }
    for (system, version) in System::ALL.into_iter().zip(versions) {
        if version.is_none() {
            writeln!(
                report.text,
                "{} manifest: invalid or unreadable",
                system.name()
            )
            .unwrap();
        }
        for requirement in list.iter().filter(|r| r.applies(system)) {
            let matching = records
                .iter()
                .filter(|r| r.system == system && r.item == requirement.id);
            // Sorted, so that the order of the files does not show.
            let exceptions: BTreeSet<_> = matching
                .clone()
                .filter_map(|r| r.exception.as_ref())
                .map(|e| (&e.name, &e.reason))
                .collect();
            let mut old = false;
            let mut other_build = false;
            let mut current = None;
            let mut conflict = false;
            for record in matching {
                if record.commit != commit {
                    old = true;
                } else if version != Version::parse(&record.build).ok() {
                    other_build |= version.is_some();
                } else {
                    let status = record.status(requirement);
                    conflict |= current.is_some_and(|prior| prior != status);
                    current = Some(status);
                }
            }
            let (status, detail) = match (version, conflict, current, other_build, old) {
                (None, ..) => (Status::Missing, " (manifest required)"),
                (_, true, ..) => (Status::Failed, " (records disagree)"),
                (_, _, Some(Status::Missing), ..) => (Status::Missing, " (required work skipped)"),
                (_, _, Some(status), ..) => (status, ""),
                (_, _, _, true, _) => (Status::Missing, " (other build)"),
                (_, _, _, _, true) => (Status::Old, ""),
                _ => (Status::Missing, ""),
            };
            report.proven &= status == Status::Proven;
            write!(
                report.text,
                "{} {}: {}{detail}",
                system.name(),
                requirement.id,
                status.label()
            )
            .unwrap();
            report.text.push('\n');
            for (name, reason) in exceptions {
                writeln!(report.text, "  exception by {name}: {reason}").unwrap();
            }
        }
    }
    report
}

fn manifest(path: &str, system: System) -> Option<Version> {
    let bytes = input::read(Path::new(path), RECORD_LIMIT).ok()?;
    let found = Manifest::read(&bytes, &FLAT).ok()?;
    (found.system == system).then(|| found.version().unwrap())
}

pub fn command(args: &[&str]) -> Result<Report> {
    let list = requirements();
    match args {
        ["check", folder, commit, linux, windows] if valid_commit(commit) => {
            let folder = input::Folder::open(Path::new(folder))?;
            let versions = [
                manifest(linux, System::Linux),
                manifest(windows, System::Windows),
            ];
            let mut records = Vec::new();
            let mut invalid = 0;
            for name in folder.records(FILE_LIMIT)? {
                match folder
                    .read(&name, RECORD_LIMIT)
                    .and_then(|bytes| Record::read(&bytes, &list))
                {
                    Ok(record) => records.push(record),
                    Err(_) => invalid += 1,
                }
            }
            Ok(check(&list, commit, versions, &records, invalid))
        }
        [
            "add",
            folder,
            commit,
            item,
            time,
            source,
            capture,
            exception @ ..,
        ] if valid_commit(commit) => {
            let exception = match exception {
                [] => None,
                ["--exception", name, reason] => Some(Exception {
                    name: (*name).into(),
                    reason: (*reason).into(),
                }),
                _ => return Err(Refused::one("use --exception NAME REASON")),
            };
            let bytes = input::read(Path::new(capture), CAPTURE_LIMIT)?;
            let record = output::capture(&bytes, commit, item, time, source, exception, &list)?;
            let folder = input::Folder::open(Path::new(folder))?;
            let name = format!(
                "{}-{}-{}-{}.evidence",
                record.system.name(),
                record.item,
                record.build,
                record.commit
            );
            folder.create(&name, &record.bytes(), RECORD_LIMIT)?;
            Ok(Report {
                text: format!("{} {}: record added\n", record.system.name(), record.item),
                proven: true,
            })
        }
        _ => Err(Refused::one(
            "use evidence add FOLDER COMMIT ITEM TIME SOURCE CAPTURE [--exception NAME REASON] or evidence check FOLDER COMMIT LINUX-MANIFEST WINDOWS-MANIFEST (full lowercase commit required)",
        )),
    }
}
