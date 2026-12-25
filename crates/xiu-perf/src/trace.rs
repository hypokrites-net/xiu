use super::*;
mod calibrate;
mod limits;
pub use calibrate::Calibration;
pub use limits::{Check, Workload};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fmt::Write as _,
    fs::File,
    io::{self, BufWriter, Write},
    path::Path,
};

#[derive(Serialize, Deserialize)]
struct Trace {
    #[serde(rename = "traceEvents")]
    events: Vec<Sample>,
    metadata: Metadata,
}
#[derive(Serialize, Deserialize)]
struct Metadata {
    /// Bucket 0 holds zero, bucket i holds [2^(i-1), 2^i) in ns or counter units.
    #[serde(default)]
    histograms: BTreeMap<String, Vec<u64>>,
    git: String,
    os: String,
    arch: String,
    #[serde(default)]
    build: String,
    cpus: usize,
    scenario: String,
    dropped: usize,
    elapsed_us: f64,
}
#[derive(Serialize, Deserialize)]
struct Sample {
    name: String,
    ph: char,
    pid: u32,
    tid: usize,
    ts: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    dur: Option<f64>,
    args: Args,
}
#[derive(Serialize, Deserialize)]
struct Args {
    value: u64,
}

fn us(ns: u64) -> f64 {
    ns as f64 / 1000.
}

/// Reserve a trace without a check-then-create race, even across processes.
pub fn create_unique(path: &Path) -> io::Result<(std::path::PathBuf, File)> {
    let mut candidate = path.to_owned();
    for index in 1..=u32::MAX {
        match File::create_new(&candidate) {
            Ok(file) => return Ok((candidate, file)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                let mut numbered = path.file_stem().ok_or(e)?.to_os_string();
                numbered.push(format!("-{index}"));
                if let Some(ext) = path.extension() {
                    numbered.push(".");
                    numbered.push(ext);
                }
                candidate.set_file_name(numbered);
            }
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::other("trace filename counter exhausted"))
}

pub fn finish(path: &Path, scenario: &str) -> io::Result<String> {
    export(scenario, || File::create_new(path))
}

pub fn finish_to(file: File, scenario: &str) -> io::Result<String> {
    export(scenario, || Ok(file))
}

fn export(scenario: &str, open: impl FnOnce() -> io::Result<File>) -> io::Result<String> {
    if START.get().is_none() {
        return Err(io::Error::other("performance recording has not started"));
    }
    let file = open()?;
    let trace = capture(scenario, 0);
    let mut out = BufWriter::new(file);
    serde_json::to_writer(&mut out, &trace)?;
    out.flush()?;
    report(&trace)
}

fn capture(scenario: &str, begin: u64) -> Trace {
    memory();
    ACTIVE.store(false, Ordering::Release);
    let mut metadata = Metadata {
        histograms: BTreeMap::new(),
        git: env!("XIU_REV").into(),
        os: std::env::consts::OS.into(),
        arch: std::env::consts::ARCH.into(),
        build: if cfg!(debug_assertions) {
            "debug"
        } else {
            env!("XIU_PROFILE")
        }
        .into(),
        cpus: std::thread::available_parallelism().map_or(1, usize::from),
        scenario: scenario.into(),
        dropped: DROPPED.load(Ordering::Relaxed),
        elapsed_us: us(now() - begin),
    };
    let mut events: Vec<_> = BLOCKS
        .iter()
        .filter_map(OnceLock::get)
        .flat_map(|b| b.iter())
        .filter_map(OnceLock::get)
        .filter(|e| e.ns >= begin)
        .map(|e| {
            let value = e.duration.unwrap_or(e.value);
            let buckets = metadata
                .histograms
                .entry(e.name.into())
                .or_insert_with(|| vec![0; 65]);
            buckets[(u64::BITS - value.leading_zeros()) as usize] += 1;
            Sample {
                name: e.name.into(),
                ph: if e.duration.is_some() { 'X' } else { 'C' },
                pid: std::process::id(),
                tid: e.tid,
                ts: us(e.ns - begin),
                dur: e.duration.map(us),
                args: Args { value: e.value },
            }
        })
        .collect();
    events.sort_by(|a, b| a.ts.total_cmp(&b.ts));
    Trace { events, metadata }
}

pub fn summary(path: &Path) -> io::Result<String> {
    report(&read(path)?)
}

fn read(path: &Path) -> io::Result<Trace> {
    let file = File::open(path)?;
    if file.metadata()?.len() > 128 << 20 {
        return Err(io::Error::other("trace exceeds 128 MiB"));
    }
    Ok(serde_json::from_reader(io::BufReader::new(file))?)
}

fn report(trace: &Trace) -> io::Result<String> {
    if trace.metadata.dropped != 0 {
        return Err(io::Error::other(format!(
            "incomplete trace: dropped={}",
            trace.metadata.dropped
        )));
    }
    let mut out = table(trace);
    if let Some(work) = Workload::parse(&trace.metadata.scenario) {
        let stats = limits::measure(trace, work)?;
        writeln!(out, "{stats}").unwrap();
    }
    Ok(out)
}

fn table(trace: &Trace) -> String {
    let mut rows = BTreeMap::new();
    for e in &trace.events {
        rows.entry((&e.name, e.dur.is_some()))
            .or_insert_with(Vec::new)
            .push(e.dur.unwrap_or(e.args.value as f64));
    }
    let mut out = format!(
        "{}  {}  dropped={}\n{:<33} {:>8} {:>12} {:>12} {:>12} {:>12}\n",
        trace.metadata.scenario.escape_default(),
        trace.metadata.git.escape_default(),
        trace.metadata.dropped,
        "span (us) / counter",
        "count",
        "p50",
        "p95",
        "p99",
        "max"
    );
    for ((name, span), mut values) in rows {
        values.sort_by(f64::total_cmp);
        let n = values.len();
        let p = |q: usize| values[(q * n).div_ceil(100) - 1];
        let label = format!(
            "{}{}",
            name.escape_default(),
            if span { " (us)" } else { "" }
        );
        writeln!(
            out,
            "{label:<33} {n:>8} {:>12.3} {:>12.3} {:>12.3} {:>12.3}",
            p(50),
            p(95),
            p(99),
            p(100)
        )
        .unwrap();
        if name == "pty.read.bytes" && trace.metadata.elapsed_us > 0. {
            writeln!(
                out,
                "  {label}/s = {:.2}",
                values.iter().sum::<f64>() * 1e6 / trace.metadata.elapsed_us
            )
            .unwrap();
        }
    }
    out
}

#[test]
fn nearest_rank_and_rates() {
    let trace = Trace {
        metadata: Metadata {
            histograms: BTreeMap::new(),
            git: String::new(),
            os: String::new(),
            arch: String::new(),
            build: String::new(),
            cpus: 1,
            scenario: String::new(),
            dropped: 0,
            elapsed_us: 2e6,
        },
        events: (1..=100)
            .rev()
            .map(|value| Sample {
                name: "pty.read.bytes".into(),
                ph: 'C',
                pid: 1,
                tid: 1,
                ts: 0.,
                dur: None,
                args: Args { value },
            })
            .collect(),
    };
    let text = table(&serde_json::from_slice(&serde_json::to_vec(&trace).unwrap()).unwrap());
    assert!(
        text.split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .contains("100 50.000 95.000 99.000 100.000")
    );
    assert!(text.contains("bytes/s = 2525.00"));
}
