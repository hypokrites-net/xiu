//! Linux has no one place for the load of a graphics card. AMD's driver says it in `gpu_busy_percent`. NVIDIA's has a
//! library of its own. Any other driver that counts at all says for every open file of a program how long each engine
//! worked for it (`drm-engine-…` in `/proc/PID/fdinfo`), so the programs have to be added up.

use std::collections::HashSet;
use std::ffi::{CStr, CString, c_char, c_int, c_uint, c_ulonglong, c_void};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

use super::{Reading, Source, Spent};
use xiu_render::CardId;

/// The open files that one look goes through in search of programs on the card. A desktop has thousands of them, which
/// takes longer than a look may, so the search goes on with the next look and round again.
const FILES: usize = 160;
/// What a program costs in that count, whatever it has open, and one that does not say it.
const PROGRAM: usize = 4;
const REFUSED: usize = 1;

/// What one open file on a card says: whose it is, and each engine's time for it with the whole time, where the driver
/// counts that itself.
#[derive(Debug, PartialEq, Eq)]
struct Client {
    id: u64,
    engines: Vec<(String, u64, Option<u64>, u64)>,
}

/// The lines of a `fdinfo`, if it is of the card at `place` and its driver counts.
fn client(text: &str, place: &str) -> Option<Client> {
    let lines = || {
        let lines = text.lines().filter_map(|line| line.split_once(':'));
        lines.map(|(key, value)| (key.trim(), value.trim()))
    };
    let value = |key: &str| lines().find(|(k, _)| *k == key).map(|(_, v)| v);
    let number = |key: &str| value(key)?.split_whitespace().next()?.parse::<u64>().ok();
    if !value("drm-pdev")?.eq_ignore_ascii_case(place) {
        return None;
    }
    let engines: Vec<_> = lines()
        .filter_map(|(key, _)| {
            let capacity = |name: &str| number(&format!("drm-engine-capacity-{name}")).unwrap_or(1);
            if let Some(name) = key.strip_prefix("drm-engine-") {
                let time = number(key).filter(|_| !name.starts_with("capacity-"))?;
                return Some((name.to_owned(), time, None, capacity(name).max(1)));
            }
            let name = key.strip_prefix("drm-cycles-")?;
            let whole = number(&format!("drm-total-cycles-{name}"))?;
            Some((
                name.to_owned(),
                number(key)?,
                Some(whole),
                capacity(name).max(1),
            ))
        })
        .collect();
    let id = number("drm-client-id")?;
    (!engines.is_empty()).then_some(Client { id, engines })
}

/// The files of the system that tell of one card.
pub(crate) struct Files {
    processes: PathBuf,
    /// The card's folder among the devices.
    device: PathBuf,
    place: String,
    own: u32,
    nvidia: Option<Nvidia>,
    began: Instant,
    /// The names of the engines, each known by its number here.
    names: Vec<String>,
    /// The open files on the card that were found: the program and the number of the file.
    known: Vec<(u32, String)>,
    /// The programs that the search has not come to yet, the next one last.
    ahead: Vec<u32>,
    /// All programs of the last look, and those of them that do not say what they have open: another person's, and the
    /// system's own.
    programs: HashSet<u32>,
    refused: HashSet<u32>,
    /// Whether the search was through once. Before that a sum would be too low.
    through: bool,
    /// Whether the driver counted Xiu's own work once.
    counts: bool,
}

impl Files {
    fn at(processes: &Path, devices: &Path, place: &str, own: u32) -> Self {
        Self {
            processes: processes.into(),
            device: devices.join(place),
            place: place.into(),
            own,
            nvidia: None,
            began: Instant::now(),
            names: Vec::new(),
            known: Vec::new(),
            ahead: Vec::new(),
            programs: HashSet::new(),
            refused: HashSet::new(),
            through: false,
            counts: false,
        }
    }

    /// Whether NVIDIA's own driver runs the card.
    fn of_nvidia(&self) -> bool {
        let driver = fs::read_link(self.device.join("driver"));
        driver.is_ok_and(|driver| driver.file_name().is_some_and(|name| name == "nvidia"))
    }

    fn told(&self) -> Option<f64> {
        let text = fs::read_to_string(self.device.join("gpu_busy_percent")).ok()?;
        Some(text.trim().parse::<u32>().ok()?.min(100) as f64 / 100.)
    }

    /// Adds the files that `pid` has open on a card. Returns what that cost.
    fn search(&mut self, pid: u32) -> usize {
        let Ok(files) = fs::read_dir(self.processes.join(format!("{pid}/fd"))) else {
            self.refused.insert(pid);
            return REFUSED;
        };
        let mut seen = PROGRAM;
        for file in files.flatten() {
            seen += 1;
            let card = fs::read_link(file.path()).is_ok_and(|to| to.starts_with("/dev/dri"));
            let found = (pid, file.file_name().to_string_lossy().into_owned());
            if card && !self.known.contains(&found) {
                self.known.push(found);
            }
        }
        seen
    }

    /// Xiu's own files are looked for each time: a renderer that was started anew has others. With `all` the search
    /// goes on through the other programs, those first that have come since the last look, and begins again where it
    /// is through.
    fn go_on(&mut self, all: bool) {
        let mut left = FILES.saturating_sub(self.search(self.own));
        if !all {
            return;
        }
        let programs = fs::read_dir(&self.processes)
            .into_iter()
            .flatten()
            .flatten();
        let programs: HashSet<u32> = programs
            .filter_map(|p| p.file_name().to_str()?.parse().ok())
            .filter(|&pid| pid != self.own)
            .collect();
        self.refused.retain(|pid| programs.contains(pid));
        if self.ahead.is_empty() {
            self.ahead = programs.difference(&self.refused).copied().collect();
        } else {
            self.ahead.extend(programs.difference(&self.programs));
        }
        self.programs = programs;
        while left > 0
            && let Some(pid) = self.ahead.pop()
        {
            left = left.saturating_sub(self.search(pid));
        }
        self.through |= self.ahead.is_empty();
    }

    /// What each program on the card says. A file that is closed, or that is another card's, is forgotten, and so is
    /// a second one of the same client, which says the same.
    fn clients(&mut self) -> Vec<Spent> {
        let mut spent: Vec<Spent> = Vec::new();
        let mut clients = Vec::new();
        for (pid, file) in std::mem::take(&mut self.known) {
            let info = self.processes.join(format!("{pid}/fdinfo/{file}"));
            // The time is that of this file: many are read, one after the other.
            let now = self.began.elapsed().as_nanos() as u64;
            let text = fs::read_to_string(info).unwrap_or_default();
            let Some(client) = client(&text, &self.place) else {
                continue;
            };
            if clients.contains(&client.id) {
                continue;
            }
            clients.push(client.id);
            self.known.push((pid, file));
            for (name, busy, whole, capacity) in client.engines {
                let engine = self.names.iter().position(|known| *known == name);
                let engine = engine.unwrap_or_else(|| {
                    self.names.push(name);
                    self.names.len() - 1
                });
                spent.push(Spent {
                    who: client.id,
                    engine: engine as u32,
                    own: pid == self.own,
                    busy,
                    whole: whole.unwrap_or(now).saturating_mul(capacity),
                });
            }
        }
        spent
    }
}

impl Source for Files {
    fn open(card: &CardId) -> Option<Self> {
        let CardId::Pci(place) = card else {
            return None;
        };
        let devices = Path::new("/sys/bus/pci/devices");
        let mut files = Self::at(Path::new("/proc"), devices, place, std::process::id());
        if files.of_nvidia() {
            files.nvidia = Some(Nvidia::open(place)?);
        }
        Some(files)
    }

    fn read(&mut self) -> Option<Reading> {
        if let Some(nvidia) = &mut self.nvidia {
            return nvidia.read(self.own);
        }
        let told = self.told();
        self.go_on(told.is_none());
        let mut engines = self.clients();
        // Xiu draws on this card. If the driver never counts that, what it says of others is no load.
        self.counts |= engines.iter().any(|spent| spent.own);
        if told.is_none() && !self.through {
            engines.clear();
        }
        (told.is_some() || self.counts).then_some(Reading {
            told,
            told_own: None,
            engines,
        })
    }
}

/// `nvmlProcessUtilizationSample_t`
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Sample {
    pid: c_uint,
    time: c_ulonglong,
    card: c_uint,
    memory: c_uint,
    encoder: c_uint,
    decoder: c_uint,
}

type Plain = unsafe extern "C" fn() -> c_int;
type ByPlace = unsafe extern "C" fn(*const c_char, *mut *mut c_void) -> c_int;
type Rates = unsafe extern "C" fn(*mut c_void, *mut [c_uint; 2]) -> c_int;
type Programs = unsafe extern "C" fn(*mut c_void, *mut Sample, *mut c_uint, c_ulonglong) -> c_int;

/// NVIDIA's management library, which comes with its driver. Xiu runs without it.
struct Nvidia {
    card: *mut c_void,
    rates: Rates,
    programs: Option<Programs>,
    end: Plain,
    /// The time of the last sample that was seen.
    seen: c_ulonglong,
}

// SAFETY: the library may be called from any thread, and the card's handle belongs to it for as long as it is open.
unsafe impl Send for Nvidia {}

impl Nvidia {
    fn open(place: &str) -> Option<Self> {
        let place = CString::new(place).ok()?;
        // SAFETY: a fixed name that ends in a zero. The library stays loaded, so what is found in it stays valid.
        let library = unsafe { libc::dlopen(c"libnvidia-ml.so.1".as_ptr(), libc::RTLD_NOW) };
        if library.is_null() {
            return None;
        }
        let find = |name: &CStr| {
            // SAFETY: the library is open, and the name ends in a zero.
            let found = unsafe { libc::dlsym(library, name.as_ptr()) };
            (!found.is_null()).then_some(found)
        };
        // SAFETY: each type is that of the function in NVIDIA's `nvml.h`.
        let (start, end, by_place, rates, programs) = unsafe {
            (
                std::mem::transmute::<*mut c_void, Plain>(find(c"nvmlInit_v2")?),
                std::mem::transmute::<*mut c_void, Plain>(find(c"nvmlShutdown")?),
                std::mem::transmute::<*mut c_void, ByPlace>(find(
                    c"nvmlDeviceGetHandleByPciBusId_v2",
                )?),
                std::mem::transmute::<*mut c_void, Rates>(find(c"nvmlDeviceGetUtilizationRates")?),
                find(c"nvmlDeviceGetProcessUtilization")
                    .map(|found| std::mem::transmute::<*mut c_void, Programs>(found)),
            )
        };
        // SAFETY: the library is started before anything else of it is called.
        if unsafe { start() } != 0 {
            return None;
        }
        // From here on it is ended with the value.
        let mut nvidia = Self {
            card: std::ptr::null_mut(),
            rates,
            programs,
            end,
            seen: 0,
        };
        // SAFETY: the place ends in a zero, and the pointer is valid for the call.
        let found = unsafe { by_place(place.as_ptr(), &mut nvidia.card) };
        (found == 0).then_some(nvidia)
    }

    fn read(&mut self, own: u32) -> Option<Reading> {
        let mut rates = [0; 2];
        // SAFETY: the card is open; `nvmlUtilization_t` is two of these numbers.
        if unsafe { (self.rates)(self.card, &mut rates) } != 0 {
            return None;
        }
        Some(Reading {
            told: Some(f64::from(rates[0].min(100)) / 100.),
            told_own: self.own(own),
            engines: Vec::new(),
        })
    }

    /// Xiu's part, from the samples since the last look.
    fn own(&mut self, own: u32) -> Option<f64> {
        const NOT_FOUND: c_int = 6;
        const TOO_SMALL: c_int = 7;
        let programs = self.programs?;
        let mut samples = vec![Sample::default(); 256];
        // Once more with the room that the library asks for.
        for _ in 0..2 {
            let mut count = samples.len() as c_uint;
            // SAFETY: the card is open, and `count` is the number of samples that there is room for.
            let told = unsafe { programs(self.card, samples.as_mut_ptr(), &mut count, self.seen) };
            match told {
                0 => {
                    samples.truncate(count as usize);
                    self.seen = samples.iter().map(|s| s.time).fold(self.seen, u64::max);
                    return Some(part(&samples, own));
                }
                // No program has done anything since.
                NOT_FOUND => return Some(0.),
                TOO_SMALL if count < 100_000 => samples.resize(count as usize, Sample::default()),
                _ => return None,
            }
        }
        None
    }
}

/// The driver's figure for the whole card is of its last second at most, and only programs that did something have
/// samples. So Xiu's part is its newest sample, if that is no older than a second before the newest of all.
fn part(samples: &[Sample], own: u32) -> f64 {
    const SECOND: c_ulonglong = 1_000_000;
    let newest = |list: &mut dyn Iterator<Item = &Sample>| list.max_by_key(|s| s.time).copied();
    let last = newest(&mut samples.iter());
    let own = newest(&mut samples.iter().filter(|sample| sample.pid == own));
    match (last, own) {
        (Some(last), Some(own)) if last.time - own.time <= SECOND => {
            f64::from(own.card.min(100)) / 100.
        }
        _ => 0.,
    }
}

impl Drop for Nvidia {
    fn drop(&mut self) {
        // SAFETY: the library was started once for this value, whose card is not used after this.
        unsafe { (self.end)() };
    }
}

#[cfg(test)]
mod tests {
    use super::super::load;
    use super::*;
    use crate::recover::tests::Folder;

    const CARD: &str = "0000:03:00.0";
    const OTHER: &str = "0000:00:02.0";

    /// A folder as `/proc` and one as that of the devices, with what a test writes there.
    struct Made(Folder);

    impl Made {
        fn new() -> Self {
            use std::sync::atomic::{AtomicU32, Ordering};
            static MADE: AtomicU32 = AtomicU32::new(0);
            let number = MADE.fetch_add(1, Ordering::Relaxed);
            let made = Self(Folder::new(&format!("graphics-{number}")));
            for place in [CARD, OTHER] {
                fs::create_dir_all(made.0.0.join("devices").join(place)).unwrap();
            }
            made
        }

        fn files(&self) -> Files {
            let (processes, devices) = (self.0.0.join("proc"), self.0.0.join("devices"));
            Files::at(&processes, &devices, CARD, 10)
        }

        /// The program `pid` has the file `fd` open: a card with these lines, or something else.
        fn open(&self, pid: u32, fd: u32, lines: Option<&str>) {
            let program = self.0.0.join(format!("proc/{pid}"));
            fs::create_dir_all(program.join("fd")).unwrap();
            fs::create_dir_all(program.join("fdinfo")).unwrap();
            let to = lines.map_or("/dev/null", |_| "/dev/dri/renderD128");
            let link = program.join(format!("fd/{fd}"));
            if fs::symlink_metadata(&link).is_err() {
                std::os::unix::fs::symlink(to, link).unwrap();
            }
            fs::write(
                program.join(format!("fdinfo/{fd}")),
                lines.unwrap_or("pos: 0\n"),
            )
            .unwrap();
        }

        fn busy(&self, place: &str, text: &str) {
            let device = self.0.0.join("devices").join(place);
            fs::write(device.join("gpu_busy_percent"), text).unwrap();
        }
    }

    /// Cycles have a whole of their own, so a test does not have to wait for time to pass.
    fn cycles(place: &str, client: u32, busy: u64, whole: u64) -> String {
        format!(
            "pos:\t0\ndrm-driver:\txe\ndrm-client-id:\t{client}\ndrm-pdev:\t{place}\n\
             drm-cycles-rcs:\t{busy}\ndrm-total-cycles-rcs:\t{whole}\n"
        )
    }

    /// The three ways in which drivers write it, after the kernel's `drm-usage-stats`.
    #[test]
    fn the_lines_of_a_file_on_the_card_are_read_as_its_driver_writes_them() {
        let i915 = "drm-driver: i915\ndrm-client-id: 7\ndrm-pdev: 0000:03:00.0\n\
                    drm-engine-render: 9288864723 ns\ndrm-engine-video: 20 ns\n\
                    drm-engine-capacity-video: 2\ndrm-total-system0: 1 KiB\n";
        let read = client(i915, CARD).unwrap();
        assert_eq!(read.id, 7);
        assert_eq!(
            read.engines,
            [
                ("render".into(), 9_288_864_723, None, 1),
                ("video".into(), 20, None, 2)
            ]
        );
        let xe = client(&cycles(CARD, 8, 30, 4000), CARD).unwrap();
        assert_eq!(xe.engines, [("rcs".into(), 30, Some(4000), 1)]);
        // Another card, a driver that does not count, and a file that is no card's.
        assert_eq!(client(i915, OTHER), None);
        assert_eq!(
            client("drm-client-id: 7\ndrm-pdev: 0000:03:00.0\n", CARD),
            None
        );
        assert_eq!(client("pos: 0\nflags: 02\n", CARD), None);
    }

    /// Two cards: what goes on on the other one is not in the figure, and a program that has the card open twice
    /// counts once.
    #[test]
    fn the_programs_on_the_card_that_draws_are_added_up() {
        let made = Made::new();
        let write = |step: u64| {
            made.open(10, 3, None);
            made.open(10, 4, Some(&cycles(CARD, 1, 100 * step, 1000 * step)));
            made.open(20, 5, Some(&cycles(CARD, 2, 300 * step, 1000 * step)));
            made.open(20, 6, Some(&cycles(CARD, 2, 300 * step, 1000 * step)));
            made.open(30, 5, Some(&cycles(OTHER, 3, 900 * step, 1000 * step)));
        };
        write(1);
        let mut files = made.files();
        let first = files.read().unwrap();
        assert_eq!((first.told, first.engines.len()), (None, 2));
        write(2);
        let second = files.read().unwrap();
        let (all, own) = load(Some(&first), &second).unwrap();
        assert!((all - 0.4).abs() < 1e-9 && (own.unwrap() - 0.1).abs() < 1e-9);
        // A program that ended is not in it any more.
        fs::remove_dir_all(made.0.0.join("proc/20")).unwrap();
        assert_eq!(files.read().unwrap().engines.len(), 1);
    }

    /// AMD's figure is of the whole card, so nobody but Xiu itself is searched.
    #[test]
    fn the_drivers_own_figure_is_that_of_the_card_that_draws() {
        let made = Made::new();
        made.busy(CARD, "37\n");
        made.busy(OTHER, "99\n");
        made.open(10, 4, Some(&cycles(CARD, 1, 100, 1000)));
        made.open(20, 5, Some(&cycles(CARD, 2, 300, 1000)));
        let read = made.files().read().unwrap();
        assert_eq!(read.told, Some(0.37));
        assert_eq!(read.engines.len(), 1);
        assert!(read.engines[0].own);
    }

    /// A driver that does not count Xiu's own work gives no figure, whatever else there is to read.
    #[test]
    fn without_a_figure_there_is_none() {
        let made = Made::new();
        assert_eq!(made.files().read(), None, "nothing is there");
        made.open(10, 4, Some("drm-client-id: 1\ndrm-pdev: 0000:03:00.0\n"));
        made.open(20, 5, Some(&cycles(CARD, 2, 300, 1000)));
        assert_eq!(made.files().read(), None);
        made.busy(CARD, "none\n");
        assert_eq!(made.files().read(), None);
    }

    /// A look stays small on a desktop with thousands of open files, and the next ones come to the rest.
    #[test]
    fn the_search_for_programs_is_spread_over_the_looks() {
        let made = Made::new();
        made.open(10, 4, Some(&cycles(CARD, 1, 100, 1000)));
        let programs = 3 * (FILES / (PROGRAM + 1)) as u32;
        for pid in 100..100 + programs {
            made.open(pid, 5, Some(&cycles(CARD, pid, 1, 1000)));
        }
        let mut files = made.files();
        let mut found = Vec::new();
        for _ in 0..5 {
            let read = files.read().expect("the driver counts Xiu's own work");
            // A sum of some of the programs would be a load that is too low.
            assert_eq!(read.engines.is_empty(), !files.through);
            found.push(files.known.len());
        }
        assert!(found[0] > 1 && found[0] <= FILES / PROGRAM, "{found:?}");
        assert!(found[1] > found[0], "{found:?}");
        assert_eq!(found[4], programs as usize + 1, "{found:?}");
        assert_eq!(files.read().unwrap().engines.len(), programs as usize + 1);
        // A program that comes in the middle of a round does not wait for the next one.
        files.ahead = (100..100 + programs).collect();
        made.open(9000, 5, Some(&cycles(CARD, 9000, 1, 1000)));
        let read = files.read().unwrap();
        assert!(read.engines.iter().any(|spent| spent.who == 9000));
        assert!(!files.ahead.is_empty());
    }

    /// A renderer that was started anew has the card open by other numbers, or for a moment not at all. The plot goes
    /// on with that, also in the middle of a round.
    #[test]
    fn xius_own_files_are_found_again_after_the_renderer_was_started_anew() {
        let made = Made::new();
        made.open(10, 4, Some(&cycles(CARD, 1, 100, 1000)));
        let mut files = made.files();
        assert_eq!(files.read().unwrap().engines.len(), 1);
        fs::remove_dir_all(made.0.0.join("proc/10")).unwrap();
        let between = files.read().expect("that is no driver without a figure");
        assert!(between.engines.is_empty());
        made.open(10, 7, Some(&cycles(CARD, 2, 0, 2000)));
        for pid in 100..100 + FILES as u32 {
            made.open(pid, 5, None);
        }
        files.ahead = (100..100 + FILES as u32).collect();
        assert_eq!(files.read().unwrap().engines.len(), 1);
    }

    /// The processor time of a look on a system without a figure of the driver's own, where all programs are searched.
    /// By hand: `cargo test --release -p xiu-app what_the_search_costs -- --ignored --nocapture`
    #[test]
    #[ignore = "a measurement"]
    fn what_the_search_costs() {
        let devices = Path::new("/sys/bus/pci/devices");
        let mut files = Files::at(Path::new("/proc"), devices, CARD, std::process::id());
        const LOOKS: u32 = 400;
        let began = super::super::tests::processor_time();
        let rounds = (0..LOOKS).filter(|_| {
            files.go_on(true);
            files.clients();
            files.ahead.is_empty()
        });
        let rounds = rounds.count();
        let each = (super::super::tests::processor_time() - began) / LOOKS;
        println!(
            "{each:?} of processor time for a look; {} programs, {} of them refused, {rounds} rounds in {LOOKS} looks",
            files.programs.len(),
            files.refused.len()
        );
    }

    /// NVIDIA's library has samples of all programs that did something: Xiu's part is that of its own newest one, and
    /// nothing when Xiu rests.
    #[test]
    fn xius_part_of_nvidias_samples_is_its_newest() {
        assert_eq!(std::mem::size_of::<Sample>(), 32, "as in `nvml.h`");
        assert_eq!(std::mem::offset_of!(Sample, card), 16);
        let sample = |pid, card, time| Sample {
            pid,
            card,
            time,
            ..Sample::default()
        };
        let mut samples = vec![
            sample(10, 40, 5_000_000),
            sample(20, 90, 5_100_000),
            sample(10, 20, 4_000_000),
        ];
        assert_eq!(part(&samples, 10), 0.4);
        assert_eq!(part(&samples, 30), 0.);
        samples.push(sample(20, 90, 6_100_000));
        assert_eq!(part(&samples, 10), 0., "Xiu has rested since");
        assert_eq!(part(&[], 10), 0.);
        let made = Made::new();
        let driver = made.0.0.join("devices").join(CARD).join("driver");
        assert!(!made.files().of_nvidia());
        std::os::unix::fs::symlink("../../../bus/pci/drivers/nvidia", driver).unwrap();
        assert!(made.files().of_nvidia());
    }
}
