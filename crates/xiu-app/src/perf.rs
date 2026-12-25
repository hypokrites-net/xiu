//! Headless workloads use the same parser and paste queue as a live tab.
use std::{
    fs::File,
    io::{self, Read, Write},
    path::{Path, PathBuf},
};
use xiu_perf::{Calibration, Check, Workload};
use xiu_pty::rules::{Action, Admit, Outbox, READ_CHUNK};
use xiu_term::{Config, Term};
mod frames;
use frames::Session;

pub const HELP: &str = "liminal-xiu perf run <echo|echo-busy|fullscreen|dense|search|switch|resize|scroll|cat|paste>\nliminal-xiu perf summary <file>\nliminal-xiu perf check <FILE...|--run|--calibrate>\nXIU_PERF=<new-file> selects the trace path or enables live profiling.";

pub fn path() -> Option<PathBuf> {
    std::env::var_os("XIU_PERF")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
}

pub fn command(args: &[String]) -> io::Result<String> {
    match args {
        [action, file] if action == "summary" => xiu_perf::summary(Path::new(file)),
        [action, option]
            if action == "check" && matches!(option.as_str(), "--run" | "--calibrate") =>
        {
            if cfg!(debug_assertions) {
                return Err(io::Error::other(format!(
                    "perf check {option} requires a release build"
                )));
            }
            xiu_perf::start()?;
            xiu_perf::pause(true);
            let once = |check: &mut Check, work| {
                let mut session = Session::open(work);
                check.record(work, || session.run(Workload::FRAMES))
            };
            if option == "--calibrate" {
                let mut calibration = Calibration::default();
                for _ in 0..Calibration::ROUNDS {
                    calibration.round(|check| {
                        Workload::ALL
                            .into_iter()
                            .try_for_each(|work| once(check, work))
                    })?;
                }
                return calibration.report();
            }
            let mut check = Check::default();
            for work in Workload::ALL {
                for _ in 0..3 {
                    once(&mut check, work)?;
                }
            }
            check.verdict()
        }
        [action, files @ ..] if action == "check" && !files.is_empty() => {
            let mut check = Check::default();
            for file in files {
                check.file(Path::new(file))?;
            }
            check.verdict()
        }
        [action, scenario]
            if action == "run"
                && (Workload::parse(scenario).is_some()
                    || matches!(scenario.as_str(), "scroll" | "cat" | "paste")) =>
        {
            xiu_perf::start()?;
            run(scenario, path(), Path::new(""))
        }
        _ => Err(io::Error::new(io::ErrorKind::InvalidInput, HELP)),
    }
}

fn run(scenario: &str, explicit: Option<PathBuf>, directory: &Path) -> io::Result<String> {
    if let Some(work) = Workload::parse(scenario) {
        xiu_perf::pause(true);
        let mut session = Session::open(work);
        xiu_perf::pause(false);
        session.run(Workload::FRAMES)?;
    } else {
        let amount = workload(scenario)?;
        xiu_perf::counter("workload.units", amount as u64);
    }
    let (dest, file) = match explicit {
        Some(path) => (path.clone(), File::create_new(path)?),
        None => xiu_perf::create_unique(&directory.join(format!("xiu-{scenario}.json")))?,
    };
    Ok(format!(
        "{}\n{}",
        dest.display(),
        xiu_perf::finish_to(file, scenario)?
    ))
}

fn consume(term: &mut Term, mut reader: impl Read) -> io::Result<usize> {
    let mut buf = vec![0; READ_CHUNK];
    let mut total = 0;
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            return Ok(total);
        }
        term.advance(&buf[..n]);
        total += n;
    }
}

fn workload(scenario: &str) -> io::Result<usize> {
    let mut term = Term::new(Config {
        cols: 120,
        rows: 40,
        ..Default::default()
    });
    let line = b"\x1b[32m0123456789abcdef\x1b[0m  The quick brown fox jumps over the lazy dog.\r\n";
    match scenario {
        "scroll" => {
            let lines = line.repeat(100_000);
            let _run = xiu_perf::span("run.scroll");
            consume(&mut term, &lines[..])?;
            Ok(100_000)
        }
        "cat" => {
            let file = std::env::temp_dir().join(format!("xiu-cat-{}.tmp", std::process::id()));
            let mut writer = File::create_new(&file)?;
            let result = (|| {
                let block = line.repeat(1024);
                for _ in 0..256 {
                    writer.write_all(&block)?
                }
                drop(writer);
                let _run = xiu_perf::span("run.cat");
                consume(&mut term, File::open(&file)?)
            })();
            std::fs::remove_file(file)?;
            result
        }
        "paste" => {
            let text = "abcd123\n".repeat(1 << 17);
            let _run = xiu_perf::span("run.paste");
            let mut queue = Outbox::new();
            let clean = xiu_term::input::clean_paste(&text);
            if queue.paste(clean.as_bytes(), true) != Admit::Queued {
                return Err(io::Error::other("paste refused"));
            }
            let mut sent = 0;
            while let Some(Action::Write(chunk)) = queue.next_action() {
                sent += std::hint::black_box(chunk).len();
            }
            sent.checked_sub(xiu_pty::rules::PASTE_START.len() + xiu_pty::rules::PASTE_END.len())
                .ok_or_else(|| io::Error::other("incomplete paste"))
        }
        _ => Err(io::Error::new(io::ErrorKind::InvalidInput, HELP)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn repeated_paste_keeps_both_traces() {
        let dir = std::env::temp_dir().join(format!("xiu-runs-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        xiu_perf::start().unwrap();
        for name in ["xiu-paste.json", "xiu-paste-1.json"] {
            xiu_perf::pause(false);
            let output = run("paste", None, &dir).unwrap();
            let file = dir.join(name);
            assert_eq!(output.lines().next().unwrap(), file.to_string_lossy());
            assert!(xiu_perf::summary(&file).unwrap().contains("run.paste"));
            let error =
                command(&["check".into(), file.to_string_lossy().into_owned()]).unwrap_err();
            assert!(error.to_string().contains("unknown workload"));
        }
        for name in ["xiu-paste.json", "xiu-paste-1.json"] {
            std::fs::remove_file(dir.join(name)).unwrap();
        }
        std::fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn scripted_sizes() {
        assert_eq!(workload("paste").unwrap(), 1 << 20);
        assert!(command(&["check".into()]).is_err());
        let error = command(&["check".into(), "--calibrate".into()]).unwrap_err();
        assert!(!cfg!(debug_assertions) || error.to_string().contains("--calibrate requires"));
        assert!(command(&["run".into(), "other".into()]).is_err());
    }
    #[test]
    fn reads_past_chunk_boundary() {
        let mut term = Term::new(Config::default());
        let input = vec![b'x'; READ_CHUNK + 7];
        assert_eq!(consume(&mut term, &input[..]).unwrap(), input.len());
    }
}
