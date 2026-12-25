//! Limits proposed from many runs on a machine that has nothing else to do. Xiu writes none
//! itself: somebody reads the report and changes `limits.rs`.
use super::limits::{Check, Stats};
use super::*;
use std::time::Duration;

/// How much of the time the slowest of a few equal pieces of work may take beyond the fastest.
const SLOWER: f64 = 0.15;
/// Processors that other programs may keep busy, and never more than a tenth of them all.
const OTHERS: f64 = 0.5;
/// The part of the time that a hypervisor may keep for other machines.
const STEAL: f64 = 0.01;
/// How far apart a workload's results may be, against their median. The check takes the middle
/// one of three runs, so three runs in a row are one result.
const SPREAD: f64 = 0.3;

/// Time that the processors spent since the system started, in ticks.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Ticks {
    all: u64,
    idle: u64,
    steal: u64,
    /// What this process used of it.
    own: u64,
}

impl Ticks {
    /// From the texts of `/proc/stat` and `/proc/self/stat`.
    fn parse(system: &str, process: &str) -> Option<Self> {
        let line = system.lines().find_map(|l| l.strip_prefix("cpu "))?;
        // user nice system idle iowait irq softirq steal, and two that are part of the first
        let times: Vec<u64> = line
            .split_whitespace()
            .take(8)
            .map(|n| n.parse().ok())
            .collect::<Option<_>>()?;
        if times.len() < 8 {
            return None;
        }
        // The name of the program is in brackets and may hold anything.
        let mut fields = process.rsplit_once(')')?.1.split_whitespace().skip(11);
        let mut own = || fields.next()?.parse::<u64>().ok();
        Some(Self {
            all: times.iter().sum(),
            idle: times[3] + times[4],
            steal: times[7],
            own: own()? + own()?,
        })
    }

    fn now() -> io::Result<Self> {
        let unknown = || io::Error::other("cannot tell here what other programs do: no limits");
        if !cfg!(target_os = "linux") {
            return Err(unknown());
        }
        let system = std::fs::read_to_string("/proc/stat")?;
        let process = std::fs::read_to_string("/proc/self/stat")?;
        Self::parse(&system, &process).ok_or_else(unknown)
    }
}

/// What else the machine did during one round.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Load {
    /// Processors kept busy by other programs.
    others: f64,
    /// The part of the time that a hypervisor took.
    steal: f64,
}

impl Load {
    fn between(a: Ticks, b: Ticks, cpus: usize) -> io::Result<Self> {
        let since = |f: fn(&Ticks) -> u64| f(&b).saturating_sub(f(&a)) as f64;
        let all = since(|t| t.all);
        if all < 10. {
            return Err(io::Error::other("the round was too short to measure"));
        }
        let busy = all - since(|t| t.idle) - since(|t| t.steal) - since(|t| t.own);
        Ok(Self {
            others: busy.max(0.) / all * cpus as f64,
            steal: since(|t| t.steal) / all,
        })
    }
}

/// The same work each time. A virtual machine does not see what its host does, but this takes
/// longer then.
fn probe() -> Duration {
    let start = Instant::now();
    let mut n = 1u64;
    for i in 0..4_000_000u64 {
        n = std::hint::black_box(n.rotate_left(5) ^ i).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    }
    std::hint::black_box(n);
    start.elapsed()
}

/// Rounds of all workloads, each with what the machine did meanwhile.
#[derive(Default)]
pub struct Calibration {
    check: Check,
    loads: Vec<Load>,
    probes: Vec<Duration>,
}

impl Calibration {
    /// Enough for a spread. An odd number has a middle run.
    pub const ROUNDS: usize = 15;

    /// One round. The workloads follow each other, so that a slow minute does not fall on the
    /// runs of one alone.
    pub fn round(&mut self, run: impl FnOnce(&mut Check) -> io::Result<()>) -> io::Result<()> {
        let before = Ticks::now()?;
        self.probes.extend((0..5).map(|_| probe()));
        run(&mut self.check)?;
        self.probes.extend((0..5).map(|_| probe()));
        let cpus = std::thread::available_parallelism()?.get();
        self.loads.push(Load::between(before, Ticks::now()?, cpus)?);
        Ok(())
    }

    /// The spread of every workload, and limits when the machine was quiet and the runs agree.
    pub fn report(self) -> io::Result<String> {
        let cpus = std::thread::available_parallelism()?.get();
        report(&self.check, &self.loads, &self.probes, cpus)
    }
}

/// The least, the middle and the greatest.
fn range(mut values: Vec<f64>) -> [f64; 3] {
    values.sort_by(f64::total_cmp);
    let n = values.len();
    let middle = values[n / 2].midpoint(values[(n - 1) / 2]);
    [values[0], middle, values[n - 1]]
}

/// To two digits, away from what was measured.
fn round(value: f64, up: bool) -> f64 {
    let unit = 10f64.powf(value.log10().floor() - 1.);
    let n = value / unit;
    // A power of ten below one is not exact.
    let n = if up {
        (n - 1e-9).ceil()
    } else {
        (n + 1e-9).floor()
    };
    if unit < 1. {
        n / (1. / unit).round()
    } else {
        n * unit
    }
}

fn report(check: &Check, loads: &[Load], probes: &[Duration], cpus: usize) -> io::Result<String> {
    let mut out = String::new();
    let mut why = Vec::new();
    let runs = check.runs();
    if runs.len() != Workload::ALL.len() || loads.len() < Calibration::ROUNDS || probes.is_empty() {
        why.push("not every workload ran often enough".to_owned());
    }
    let worst = |f: fn(&Load) -> f64| loads.iter().map(f).fold(0., f64::max);
    let (others, steal) = (worst(|l| l.others), worst(|l| l.steal));
    // Half of the pieces of work: a single one that was interrupted says little.
    let slower = {
        let times = probes.iter().map(Duration::as_secs_f64).collect::<Vec<_>>();
        let rounds = times.chunks(10).map(|r| range(r.to_vec())[1]);
        let least = times.iter().copied().fold(f64::MAX, f64::min);
        rounds.fold(0., f64::max) / least - 1.
    };
    writeln!(
        out,
        "machine: {cpus} processors, at most {others:.2} busy for others, {:.1}% steal, equal work up to {:.0}% slower",
        steal * 100.,
        slower * 100.
    )
    .unwrap();
    let allowed = OTHERS.min(cpus as f64 / 10.);
    if others > allowed {
        why.push(format!(
            "other programs kept {others:.2} processors busy, over {allowed:.2}"
        ));
    }
    if steal > STEAL {
        why.push("a hypervisor gave time to other machines".into());
    }
    if slower > SLOWER {
        why.push("equal work did not take equal time".into());
    }
    let mut proposed = String::new();
    for (work, runs) in runs {
        let results = |metric: fn(&Stats) -> f64| {
            let middle = |three: &[Stats]| range(three.iter().map(metric).collect())[1];
            range(runs.chunks(3).map(middle).collect())
        };
        let (p95, fps) = (results(|s| s.p95), results(|s| s.fps));
        let spread = |[least, middle, most]: [f64; 3]| (most - least) / middle;
        writeln!(
            out,
            "{} ({} runs) p95 us {:.2} ({:.2} to {:.2}, spread {:.0}%)  frames/s {:.2} ({:.2} to {:.2}, spread {:.0}%)",
            work.name(),
            runs.len(),
            p95[1],
            p95[0],
            p95[2],
            spread(p95) * 100.,
            fps[1],
            fps[0],
            fps[2],
            spread(fps) * 100.
        )
        .unwrap();
        if runs.len() < Calibration::ROUNDS {
            why.push(format!("{} ran {} times only", work.name(), runs.len()));
        }
        if spread(p95).max(spread(fps)) > SPREAD {
            why.push(format!("the results of {} are too far apart", work.name()));
        }
        // Half as fast as the middle result. The spread keeps the slowest far from that.
        writeln!(
            proposed,
            "propose {}: p95 <= {} us, frames/s >= {}",
            work.name(),
            round(p95[1] * 2., true),
            round(fps[1] / 2., false)
        )
        .unwrap();
    }
    if why.is_empty() {
        out.push_str(&proposed);
        Ok(out)
    } else {
        for why in why {
            writeln!(out, "no limits: {why}").unwrap();
        }
        Err(io::Error::other(out))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const QUIET: Load = Load {
        others: 0.1,
        steal: 0.,
    };

    fn stats(p95: f64, fps: f64) -> Stats {
        Stats {
            p50: p95 / 2.,
            p95,
            p99: p95,
            fps,
            queue: 1,
            bytes: 1,
        }
    }

    fn told(
        change: impl FnOnce(&mut Check, &mut Vec<Load>, &mut Vec<Duration>),
    ) -> io::Result<String> {
        let mut check = Check::default();
        for work in Workload::ALL {
            for i in 0..Calibration::ROUNDS {
                let i = i as f64;
                check.push(work, stats(100. + i, 1000. - i));
            }
        }
        let mut loads = vec![QUIET; Calibration::ROUNDS];
        let mut probes = vec![Duration::from_micros(1000); Calibration::ROUNDS * 10];
        change(&mut check, &mut loads, &mut probes);
        report(&check, &loads, &probes, 8)
    }

    fn refused(change: impl FnOnce(&mut Check, &mut Vec<Load>, &mut Vec<Duration>)) -> String {
        let why = told(change).unwrap_err().to_string();
        assert!(!why.contains("propose"), "{why}");
        assert!(why.contains("spread"), "{why}");
        why
    }

    #[test]
    fn a_quiet_machine_gets_a_spread_and_limits() {
        // A single piece of work that was interrupted is no load, and one slow run no result.
        let text = told(|check, _, probes| {
            probes[7] *= 3;
            check.replace(Workload::Resize, 14, stats(900., 90.));
        })
        .unwrap();
        assert!(text.contains("echo (15 runs) p95 us 107.00 (101.00 to 113.00, spread 11%)"));
        assert!(text.contains("frames/s 993.00 (987.00 to 999.00, spread 1%)"));
        assert_eq!(text.matches("propose ").count(), Workload::ALL.len());
        assert!(text.contains("propose resize: p95 <= 220 us, frames/s >= 490"));
        assert!(!text.contains("no limits"));
    }

    #[test]
    fn limits_have_two_digits_and_err_towards_room() {
        let text = told(|check, _, _| {
            for i in 0..Calibration::ROUNDS {
                let slow = i == 3;
                let (p95, fps) = if slow { (1.29, 71.) } else { (1., 100.) };
                check.replace(Workload::Echo, i, stats(p95, fps));
            }
        })
        .unwrap();
        assert!(text.contains("propose echo: p95 <= 2 us, frames/s >= 50"));
        assert_eq!(round(0.0123, true), 0.013);
        assert_eq!(round(12345., true), 13000.);
        assert_eq!(round(12345., false), 12000.);
        assert_eq!(round(200., true), 200.);
        assert_eq!(round(200., false), 200.);
    }

    #[test]
    fn a_busy_machine_gets_no_limits() {
        // One round is enough.
        let why = refused(|_, loads, _| loads[9].others = 0.6);
        assert!(why.contains("other programs kept 0.60"));
        let why = refused(|_, loads, _| loads[14].steal = 0.02);
        assert!(why.contains("a hypervisor"));
        let why = refused(|_, _, probes| {
            for p in &mut probes[20..30] {
                *p = *p * 6 / 5;
            }
        });
        assert!(why.contains("equal work"));
    }

    #[test]
    fn too_few_runs_and_runs_that_disagree_get_no_limits() {
        refused(|_, loads, _| loads.truncate(14));
        let why = refused(|check, _, _| {
            for run in [6, 8] {
                check.replace(Workload::Dense, run, stats(150., 1000.));
            }
        });
        assert!(why.contains("the results of dense are too far apart"));
        let why = refused(|check, _, _| {
            for run in [0, 1] {
                check.replace(Workload::Search, run, stats(100., 600.));
            }
        });
        assert!(why.contains("the results of search are too far apart"));
        assert!(report(&Check::default(), &[], &[], 8).is_err());
    }

    #[test]
    fn the_load_of_others_is_what_is_not_ours_or_idle() {
        let process =
            |own: u64| format!("7 (a) b 1 2) S 1 7 7 0 -1 4 9 9 9 9 {own} 20 5 5 20 0 1 0 300");
        let system = |user: u64, idle: u64, steal: u64| {
            format!("cpu  {user} 0 10 {idle} 5 0 0 {steal} 3 0\ncpu0 1 1 1 1 1 1 1 1 1 1\n")
        };
        let a = Ticks::parse(&system(100, 1000, 0), &process(50)).unwrap();
        assert_eq!(
            a,
            Ticks {
                all: 1115,
                idle: 1005,
                steal: 0,
                own: 70
            }
        );
        let b = Ticks::parse(&system(200, 1290, 10), &process(110)).unwrap();
        let load = Load::between(a, b, 4).unwrap();
        // 400 ticks passed: 290 idle, 10 stolen, 60 ours and 40 of others.
        assert!((load.others - 0.4).abs() < 1e-9 && (load.steal - 0.025).abs() < 1e-9);
        assert!(Load::between(a, a, 4).is_err());
        assert!(Ticks::parse("cpu 1 2 3", &process(1)).is_none());
        assert!(Ticks::parse(&system(1, 1, 1), "7 (a").is_none());
        assert_eq!(Ticks::now().is_ok(), cfg!(target_os = "linux"));
    }
}
