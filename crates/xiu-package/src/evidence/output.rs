//! Parsers for the saved output of the release commands. Raw diagnostics stay in the capture.

use super::*;

pub(super) fn capture(
    bytes: &[u8],
    commit: &str,
    item: &str,
    time: &str,
    source: &str,
    exception: Option<Exception>,
    list: &[Requirement<'_>],
) -> Result<Record> {
    let bad = || Refused::one("capture is empty, malformed, or incomplete");
    let text = std::str::from_utf8(bytes).map_err(|_| bad())?;
    let mut lines = text
        .strip_suffix('\n')
        .ok_or_else(bad)?
        .split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line));
    let mut header = |prefix| {
        lines
            .next()
            .and_then(|line| line.strip_prefix(prefix))
            .ok_or_else(bad)
    };
    header("xiu-evidence-output 1")
        .and_then(|tail| if tail.is_empty() { Ok(()) } else { Err(bad()) })?;
    let captured_commit = header("commit ")?;
    if captured_commit != commit {
        return Err(Refused::one("capture is of another commit"));
    }
    let system = header("system ")?;
    let system = System::ALL
        .into_iter()
        .find(|s| s.name() == system)
        .ok_or_else(bad)?;
    let build = header("build ")?;
    if header("item ")? != item || lines.next() != Some("") {
        return Err(bad());
    }
    let requirement = list
        .iter()
        .find(|r| r.id == item && r.applies(system))
        .ok_or_else(|| Refused::one("item is not required on this system"))?;
    let Some(exit) = lines
        .next_back()
        .and_then(|line| line.strip_prefix("xiu-evidence-exit "))
        .and_then(|code| code.parse::<u8>().ok())
    else {
        return Err(bad());
    };
    let result = if exit == 0 {
        Outcome::Passed
    } else {
        Outcome::Failed
    };
    let mut skipped = BTreeSet::new();
    let mut body = Vec::new();
    for line in lines {
        if line.starts_with("xiu-evidence-exit ") || line.starts_with("xiu-evidence-output ") {
            return Err(bad());
        }
        if let Some(name) = line.strip_prefix("xiu-evidence-skip: ") {
            if !key(name) {
                return Err(bad());
            }
            skipped.insert(name.into());
        } else if !line.trim().is_empty() {
            body.push(line);
        }
    }
    let Some(last) = body.last() else {
        return Err(bad());
    };
    let detail = match requirement.kind {
        Kind::Tests | Kind::PageSet => {
            let counts = cargo_tests(&body, requirement.kind, &mut skipped)?;
            Detail::CargoTests { counts }
        }
        Kind::Clippy => {
            let last = last.trim_start();
            let finished = last.strip_prefix("Finished ").is_some_and(|tail| {
                tail.contains(" profile ") && tail.contains(" in ") && tail.ends_with('s')
            });
            let failed = last.starts_with("error: could not compile ");
            if !((result == Outcome::Passed && finished) || (result == Outcome::Failed && failed)) {
                return Err(Refused::one("capture lacks the final Clippy result"));
            }
            Detail::Clippy
        }
        Kind::Performance => {
            if let Some(first) = body[0].strip_prefix("liminal-xiu: ") {
                body[0] = first;
            }
            if performance(body.iter().copied())? != result {
                return Err(Refused::one("performance verdict and exit status disagree"));
            }
            Detail::Performance {
                report: body.into_iter().map(str::to_owned).collect(),
            }
        }
        Kind::Installer | Kind::CheckByHand => {
            let [line] = body[..] else {
                return Err(bad());
            };
            let observed = line.strip_prefix("observed: ").ok_or_else(bad)?;
            Detail::Observation {
                observed: observed.into(),
            }
        }
    };
    let record = Record {
        format: 1,
        item: item.into(),
        kind: requirement.kind,
        system,
        commit: commit.into(),
        build: build.into(),
        time: time.into(),
        result,
        source: source.into(),
        skipped,
        detail,
        exception,
    };
    if !record.valid(list) {
        return Err(Refused::one(
            "invalid evidence fields or result inconsistent with captured output",
        ));
    }
    Ok(record)
}

fn count(field: &str, name: &str) -> Option<u32> {
    let (number, label) = field.split_once(' ')?;
    (label == name).then(|| number.parse().ok()).flatten()
}

fn test_summary(line: &str) -> Option<[u32; 5]> {
    let (outcome, rest) = line.strip_prefix("test result: ")?.split_once(". ")?;
    let mut fields = rest.split("; ");
    let mut counts = [0; 5];
    for (value, label) in
        counts
            .iter_mut()
            .zip(["passed", "failed", "ignored", "measured", "filtered out"])
    {
        *value = count(fields.next()?, label)?;
    }
    if !matches!((outcome, counts[1]), ("ok", 0) | ("FAILED", 1..)) {
        return None;
    }
    // Some libtest versions omit timing when there is no monotonic clock.
    if let Some(field) = fields.next() {
        let elapsed = field.strip_prefix("finished in ")?.strip_suffix('s')?;
        if !decimal(elapsed) || fields.next().is_some() {
            return None;
        }
    }
    Some(counts)
}

#[derive(Default)]
struct Suite {
    running: u32,
    passed: u32,
    failed: Vec<String>,
    ignored: Vec<String>,
}

fn cargo_tests(body: &[&str], kind: Kind, skipped: &mut BTreeSet<String>) -> Result<Tests> {
    let bad = || Refused::one("capture lacks complete Cargo test results and names");
    let mut totals = [0u32; 5];
    let mut counts = Tests::default();
    let mut suite: Option<Suite> = None;
    let mut awaiting_suite = false;
    let mut page_set = false;
    for line in body {
        let line = line.trim();
        if line.starts_with("Running unittests ")
            || line.starts_with("Running tests")
            || line.starts_with("Doc-tests ")
        {
            if awaiting_suite || suite.is_some() {
                return Err(bad());
            }
            awaiting_suite = true;
        } else if let Some(rest) = line.strip_prefix("running ") {
            if let Some(running) = count(rest, "tests").or_else(|| count(rest, "test")) {
                if suite.is_some() {
                    return Err(bad());
                }
                awaiting_suite = false;
                suite = Some(Suite {
                    running,
                    ..Suite::default()
                });
            }
        } else if line.starts_with("test result: ") {
            let Suite {
                running,
                passed,
                failed,
                ignored,
            } = suite.take().ok_or_else(bad)?;
            let values = test_summary(line).ok_or_else(bad)?;
            if values[..4].iter().map(|&n| u64::from(n)).sum::<u64>() != u64::from(running)
                || passed != values[0]
                || failed.len() != values[1] as usize
                || ignored.len() != values[2] as usize
            {
                return Err(bad());
            }
            for (total, value) in totals.iter_mut().zip(values) {
                *total = total.checked_add(value).ok_or_else(bad)?;
            }
            counts.failed_names.extend(failed);
            counts.ignored_names.extend(ignored);
        } else if let Some((name, status)) = line
            .strip_prefix("test ")
            .and_then(|rest| rest.rsplit_once(" ... "))
        {
            let current = suite.as_mut().ok_or_else(bad)?;
            if !test_name(name) {
                return Err(bad());
            }
            page_set |= name == "page::page_set::frozen_page_set";
            match status {
                "ok" => current.passed += 1,
                "FAILED" => current.failed.push(name.into()),
                "ignored" => current.ignored.push(name.into()),
                _ if status.starts_with("ignored, ") => current.ignored.push(name.into()),
                _ if status.starts_with("bench:") => (),
                _ => return Err(bad()),
            }
        }
        let skip = if line.starts_with("Skipping page-set pixels: no graphics adapter") {
            "page-set-pixels"
        } else if line.starts_with("Skipping GPU test: no adapter:") {
            "gpu-tests"
        } else if line.starts_with("skipped: this kernel keeps /proc/self owned") {
            "store-dumpable"
        } else if line.starts_with("no system fonts; skipping the page rasterizer") {
            "page-system-fonts"
        } else if line.starts_with("no installed variable weight face with H, skipping") {
            "page-variable-font"
        } else if line.starts_with("no regular static system font, skipping") {
            "page-static-font"
        } else {
            continue;
        };
        skipped.insert(skip.into());
    }
    if awaiting_suite || suite.is_some() || (kind == Kind::PageSet && !page_set) {
        return Err(bad());
    }
    [
        counts.passed,
        counts.failed,
        counts.ignored,
        counts.measured,
        counts.filtered,
    ] = totals;
    if kind == Kind::Tests && counts.filtered != 0 {
        skipped.insert("filtered-tests".into());
    }
    counts.failed_names.sort();
    counts.ignored_names.sort();
    Ok(counts)
}

fn decimal(value: &str) -> bool {
    let (integer, fraction) = value.split_once('.').unwrap_or((value, "0"));
    !integer.is_empty()
        && !fraction.is_empty()
        && integer
            .bytes()
            .chain(fraction.bytes())
            .all(|b| b.is_ascii_digit())
        && value.parse::<f64>().is_ok_and(f64::is_finite)
}

pub(super) fn performance<'a>(mut lines: impl Iterator<Item = &'a str>) -> Result<Outcome> {
    let bad = || Refused::one("capture lacks the complete seven-workload performance verdict");
    let mut outcome = Outcome::Passed;
    for workload in [
        "echo",
        "echo-busy",
        "fullscreen",
        "dense",
        "search",
        "switch",
        "resize",
    ] {
        let fields: Vec<_> = lines
            .next()
            .ok_or_else(bad)?
            .split_ascii_whitespace()
            .collect();
        let [
            result @ ("PASS" | "FAIL"),
            name,
            "(3",
            "runs)",
            "prepared",
            "us",
            p50,
            p95,
            p99,
            fps,
            "frames/s",
            "max",
            queue,
            "B",
            bytes,
            "B",
            "parsed",
            "limits",
            "p95",
            "<=",
            limit,
            "us,",
            "frames/s",
            ">=",
            minimum,
        ] = fields[..]
        else {
            return Err(bad());
        };
        if name != workload
            || ![fps, limit, minimum].into_iter().all(decimal)
            || ![(p50, "p50="), (p95, "p95="), (p99, "p99=")]
                .into_iter()
                .all(|(field, prefix)| field.strip_prefix(prefix).is_some_and(decimal))
            || queue
                .strip_prefix("queue=")
                .and_then(|n| n.parse::<u64>().ok())
                .is_none()
            || bytes.parse::<u64>().is_err()
        {
            return Err(bad());
        }
        if result == "FAIL" {
            outcome = Outcome::Failed;
        }
    }
    if lines.next().is_some() {
        return Err(bad());
    }
    Ok(outcome)
}
