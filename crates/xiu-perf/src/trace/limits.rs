use super::*;
use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Workload {
    Echo,
    Busy,
    Fullscreen,
    Dense,
    Search,
    Switch,
    Resize,
}

use Workload::*;

impl Workload {
    pub const ALL: [Self; 7] = [Echo, Busy, Fullscreen, Dense, Search, Switch, Resize];
    pub const FRAMES: usize = 100;

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|w| w.name() == s)
    }

    pub fn name(self) -> &'static str {
        match self {
            Echo => "echo",
            Busy => "echo-busy",
            Fullscreen => "fullscreen",
            Dense => "dense",
            Search => "search",
            Switch => "switch",
            Resize => "resize",
        }
    }

    pub fn latency(self) -> &'static str {
        match self {
            Echo => "key.to_prepared",
            Busy => "busy.key.to_prepared",
            Fullscreen => "fullscreen.to_prepared",
            Dense => "dense.to_prepared",
            Search => "search.to_prepared",
            Switch => "switch.to_prepared",
            Resize => "resize.to_prepared",
        }
    }

    // Maximum p95 microseconds and minimum sustained frames/s.
    fn limits(self) -> io::Result<(f64, f64)> {
        let (windows, linux) = match self {
            Echo => ((60., 16000.), (75., 12800.)),
            Busy => ((300., 4000.), (375., 3200.)),
            Fullscreen => ((4500., 240.), (5625., 192.)),
            Dense => ((2000., 700.), (2500., 560.)),
            Search => ((5500., 200.), (6875., 160.)),
            Switch => ((1000., 1400.), (1250., 1120.)),
            Resize => ((1600., 1000.), (2000., 800.)),
        };
        match std::env::consts::OS {
            "windows" => Ok(windows),
            "linux" => Ok(linux),
            os => Err(io::Error::other(format!("no performance limits for {os}"))),
        }
    }
}

pub(super) struct Stats {
    pub(super) p50: f64,
    pub(super) p95: f64,
    pub(super) p99: f64,
    pub(super) fps: f64,
    pub(super) queue: u64,
    pub(super) bytes: u64,
}

impl fmt::Display for Stats {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "prepared us p50={:.2} p95={:.2} p99={:.2}  {:.2} frames/s  max queue={} B  {} B parsed",
            self.p50, self.p95, self.p99, self.fps, self.queue, self.bytes
        )
    }
}

pub(super) fn measure(trace: &Trace, work: Workload) -> io::Result<Stats> {
    let m = &trace.metadata;
    let invalid = |why: &str| io::Error::other(format!("{}: {why}", work.name()));
    if m.dropped > 0 || !m.elapsed_us.is_finite() || m.elapsed_us <= 0. {
        return Err(invalid("incomplete trace or invalid elapsed time"));
    }
    for e in &trace.events {
        if !e.ts.is_finite()
            || e.ts < 0.
            || e.ts + e.dur.unwrap_or_default() > m.elapsed_us + 0.001
            || !matches!((e.ph, e.dur), ('C', None) | ('X', Some(_)))
            || e.dur.is_some_and(|d| !d.is_finite() || d < 0.)
        {
            return Err(invalid("invalid event"));
        }
    }
    let series = |name: &str, ph, count| {
        let samples: Vec<_> = trace.events.iter().filter(|e| e.name == name).collect();
        if samples.len() != count || samples.iter().any(|s| s.ph != ph) {
            return Err(invalid(&format!(
                "{} samples of {name}, expected {count}",
                samples.len()
            )));
        }
        Ok(samples)
    };
    let n = Workload::FRAMES;
    let run = series("run.frames", 'X', 1)?[0];
    let duration = run.dur.unwrap();
    if duration <= 0. {
        return Err(invalid("empty run"));
    }
    let spans = series(work.latency(), 'X', n)?;
    let layout = series("layout.viewport", 'X', n)?;
    let draw = series("draw_list.build", 'X', n)?;
    let submit = series("gpu.submit", 'X', n)?;
    let parses = match work {
        Busy => 4,
        Switch | Resize => 0,
        _ => 1,
    };
    let parse = series("term.parse", 'X', n * parses)?;
    let bytes = series("frame.bytes", 'C', n)?;
    let queue = series("queue.bytes", 'C', n)?;
    let operation = match work {
        Search => Some("term.search"),
        Resize => Some("term.resize"),
        Echo | Busy => Some("input.encode"),
        _ => None,
    }
    .map(|name| series(name, 'X', n))
    .transpose()?;
    let end = |s: &Sample| s.ts + s.dur.unwrap();
    let mut previous = run.ts;
    let mut times = Vec::with_capacity(n);
    let mut total = 0u64;
    for i in 0..n {
        let span = spans[i];
        // Timestamps in the JSON are in us. Allow one ns of rounding
        // when adding a separately converted start and duration.
        let before_layout = |e: &Sample| e.ts >= span.ts && end(e) <= layout[i].ts + 0.001;
        if span.ts + 0.001 < previous
            || end(span) <= span.ts
            || layout[i].ts < span.ts
            || end(layout[i]) > end(span) + 0.001
            || draw[i].ts < layout[i].ts
            || end(draw[i]) > end(layout[i]) + 0.001
            || operation.as_ref().is_some_and(|ops| !before_layout(ops[i]))
            || !parse[i * parses..(i + 1) * parses]
                .iter()
                .all(|p| before_layout(p))
            || submit[i].ts + 0.001 < end(span)
            || queue[i].ts + 0.001 < end(submit[i])
            || bytes[i].ts + 0.001 < end(submit[i])
            || bytes[i].ts.max(queue[i].ts) > end(run) + 0.001
        {
            return Err(invalid("missing or inconsistent frame spans"));
        }
        previous = bytes[i].ts.max(queue[i].ts);
        times.push(span.dur.unwrap());
        let amount = bytes[i].args.value;
        if (amount == 0) != (parses == 0)
            || queue[i].args.value > amount
            || (amount > 0 && queue[i].args.value == 0)
        {
            return Err(invalid("inconsistent work counters"));
        }
        total = total
            .checked_add(amount)
            .ok_or_else(|| invalid("byte overflow"))?;
    }
    times.sort_by(f64::total_cmp);
    let fps = n as f64 * 1e6 / duration;
    if !fps.is_finite() {
        return Err(invalid("invalid frame rate"));
    }
    let percentile = |p: usize| times[(p * n).div_ceil(100) - 1];
    Ok(Stats {
        p50: percentile(50),
        p95: percentile(95),
        p99: percentile(99),
        fps,
        queue: queue.iter().map(|e| e.args.value).max().unwrap(),
        bytes: total,
    })
}

/// Validate every repetition before reducing its metrics. Keep no raw events from files.
#[derive(Default)]
pub struct Check(BTreeMap<Workload, Vec<Stats>>);

impl Check {
    pub fn file(&mut self, path: &Path) -> io::Result<()> {
        self.add(&read(path)?)
    }

    /// A single process owns the recorder. Snapshot only this interval, leaving
    /// the drop count cumulative so an overflow invalidates the entire suite.
    pub fn record(
        &mut self,
        work: Workload,
        run: impl FnOnce() -> io::Result<()>,
    ) -> io::Result<()> {
        pause(false);
        let begin = now();
        run()?;
        self.add(&capture(work.name(), begin))
    }

    fn add(&mut self, trace: &Trace) -> io::Result<()> {
        let m = &trace.metadata;
        let work =
            Workload::parse(&m.scenario).ok_or_else(|| io::Error::other("unknown workload"))?;
        if m.build != "release"
            || m.os != std::env::consts::OS
            || m.arch != std::env::consts::ARCH
            || m.cpus == 0
        {
            return Err(io::Error::other(format!(
                "{}: expected a native release trace",
                work.name()
            )));
        }
        let stats = measure(trace, work)?;
        self.push(work, stats);
        Ok(())
    }

    pub(super) fn push(&mut self, work: Workload, stats: Stats) {
        self.0.entry(work).or_default().push(stats);
    }

    pub(super) fn runs(&self) -> &BTreeMap<Workload, Vec<Stats>> {
        &self.0
    }

    #[cfg(test)]
    pub(super) fn replace(&mut self, work: Workload, run: usize, stats: Stats) {
        self.0.get_mut(&work).unwrap()[run] = stats;
    }

    pub fn verdict(self) -> io::Result<String> {
        if self.0.is_empty() {
            return Err(io::Error::other("no runs"));
        }
        let mut out = String::new();
        let mut failed = false;
        for (work, runs) in self.0 {
            let (max, min) = work.limits()?;
            let median = |metric: fn(&Stats) -> f64| {
                let mut values: Vec<_> = runs.iter().map(metric).collect();
                values.sort_by(f64::total_cmp);
                let i = values.len() / 2;
                values[i].midpoint(values[(values.len() - 1) / 2])
            };
            let stats = Stats {
                p50: median(|s| s.p50),
                p95: median(|s| s.p95),
                p99: median(|s| s.p99),
                fps: median(|s| s.fps),
                queue: runs.iter().map(|s| s.queue).max().unwrap(),
                bytes: runs[0].bytes,
            };
            let slow = stats.p95 > max || stats.fps < min;
            failed |= slow;
            writeln!(
                out,
                "{} {} ({} runs) {stats}  limits p95 <= {max} us, frames/s >= {min}",
                if slow { "FAIL" } else { "PASS" },
                work.name(),
                runs.len()
            )
            .unwrap();
        }
        if failed {
            Err(io::Error::other(out))
        } else {
            Ok(out)
        }
    }
}
