//! Native persistence. A single bounded pack makes pruning and replacement one
//! transaction. An OS file lock serializes recovery, merge and rename.
use crate::atlas::Record;
use crate::{Bitmap, CacheError, Glyph, GlyphCache, GlyphKey, Strike, face_hash};
use serde::{Deserialize, Serialize};
use std::{
    cmp::Reverse,
    collections::HashMap,
    env,
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicU32, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

#[cfg(unix)]
mod unix;
#[cfg(unix)]
use unix as private;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows as private;
#[cfg(test)]
mod tests;

const PACK_VERSION: u32 = 3;
const EXPIRE_AFTER: u8 = 4;
// Checkpoints with uses by the same consumer at other strikes.
const STRIKE_EXPIRE_AFTER: u8 = 8;
const PACK: &str = "warm.pack";
const TEMP: &str = "warm.tmp";
const PACK_BYTES: usize = 2 << 20;
const PER_STRIKE: usize = 64;
const PER_CONSUMER: usize = 128;
pub const PRELOAD_GLYPHS: usize = 128;
pub const PRELOAD_BYTES: usize = 1 << 20;
pub const SAVE_PERIOD: Duration = Duration::from_secs(60);

#[derive(Serialize, Deserialize)]
struct Header {
    version: u32,
    key: GlyphKey,
    count: u32,
    idle: u8,
    #[serde(default)]
    strike_idle: u8,
    width: u16,
    height: u16,
    left: i32,
    top: i32,
}

struct SavedGlyph {
    record: Arc<Record>,
    count: u32,
    idle: u8,
    strike_idle: u8,
}

fn replayable(key: &GlyphKey) -> bool {
    !matches!(&key.glyph, Glyph::Terminal { grapheme, .. } if grapheme.is_empty())
}

fn consumer(key: &GlyphKey) -> usize {
    usize::from(matches!(key.glyph, Glyph::Terminal { .. }))
}

fn encode(glyph: &SavedGlyph) -> io::Result<Vec<u8>> {
    let b = &glyph.record.bitmap;
    let meta = serde_json::to_vec(&Header {
        version: PACK_VERSION,
        key: (*glyph.record.key).clone(),
        count: glyph.count,
        idle: glyph.idle,
        strike_idle: glyph.strike_idle,
        width: b.width,
        height: b.height,
        left: b.left,
        top: b.top,
    })?;
    let mut payload = Vec::with_capacity(4 + meta.len() + b.pixels.len());
    payload.extend_from_slice(&(meta.len() as u32).to_le_bytes());
    payload.extend(meta);
    payload.extend_from_slice(&b.pixels);
    Ok(payload)
}

fn decode(payload: &[u8]) -> Option<SavedGlyph> {
    let (len, rest) = payload.split_at_checked(4)?;
    let len = u32::from_le_bytes(len.try_into().ok()?) as usize;
    if len > 4096 {
        return None;
    }
    let (meta, pixels) = rest.split_at_checked(len)?;
    let h: Header = serde_json::from_slice(meta).ok()?;
    if h.version != PACK_VERSION
        || h.count == 0
        || h.idle >= EXPIRE_AFTER
        || h.strike_idle >= STRIKE_EXPIRE_AFTER
        || !h.key.valid()
        || !replayable(&h.key)
    {
        return None;
    }
    let bitmap = Bitmap {
        width: h.width,
        height: h.height,
        top: h.top,
        left: h.left,
        pixels: pixels.into(),
    };
    bitmap.valid(&h.key).then(|| SavedGlyph {
        count: h.count,
        idle: h.idle,
        strike_idle: h.strike_idle,
        record: Arc::new(Record {
            key: Arc::new(h.key),
            pending: AtomicU32::new(0),
            bitmap,
        }),
    })
}

/// A verified private directory. Keep the directory handle pinned while using it.
pub struct DiskStore {
    path: PathBuf,
    _directories: Vec<File>,
}

impl DiskStore {
    pub fn from_environment() -> io::Result<Self> {
        let absolute = |name| {
            env::var_os(name)
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
        };
        #[cfg(windows)]
        let base = absolute("LOCALAPPDATA");
        #[cfg(unix)]
        let base = absolute("XDG_CACHE_HOME").or_else(|| Some(absolute("HOME")?.join(".cache")));
        Self::open(&base.ok_or(io::ErrorKind::NotFound)?)
    }

    /// `base` is the user's trusted XDG cache or Local AppData directory.
    pub fn open(base: &Path) -> io::Result<Self> {
        if !base.is_absolute() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        fs::create_dir_all(base)?;
        #[cfg(windows)]
        let components = ["xiu", "cache", "glyphs"].as_slice();
        #[cfg(unix)]
        let components = ["xiu", "glyphs"].as_slice();
        let mut path = base.to_owned();
        let mut directories = Vec::new();
        for name in components {
            path.push(name);
            match private::create_cache_dir(&path) {
                Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(e),
                _ => (),
            }
            directories.push(private::open_directory(&path, *name == "glyphs")?);
        }
        #[cfg(target_os = "linux")]
        let path = {
            use std::os::fd::AsRawFd;
            PathBuf::from(format!(
                "/proc/self/fd/{}",
                directories.last().unwrap().as_raw_fd()
            ))
        };
        Ok(Self {
            path,
            _directories: directories,
        })
    }

    fn lock(&self) -> io::Result<File> {
        let path = self.path.join("writer.lock");
        let file = match private::create_cache_file(&path) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => private::open_file(&path, true)?,
            other => other?,
        };
        file.lock()?;
        // Only a crashed writer can have left this name behind.
        match fs::remove_file(self.path.join(TEMP)) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(file),
        }
    }

    fn records(&self) -> io::Result<Vec<SavedGlyph>> {
        let file = match private::open_file(&self.path.join(PACK), false) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            other => other?,
        };
        if file.metadata()?.len() > PACK_BYTES as u64 {
            return Ok(Vec::new());
        }
        let mut bytes = Vec::new();
        file.take(PACK_BYTES as u64 + 1).read_to_end(&mut bytes)?;
        let mut rest = bytes.as_slice();
        let mut records = Vec::new();
        // Skip a bad record when its framing survived. A damaged length or
        // incomplete tail can lose later hits, all recoverable by rasterizing.
        for _ in 0..2 * PER_CONSUMER {
            let Some((prefix, body)) = rest.split_at_checked(36) else {
                break;
            };
            let len = u32::from_le_bytes(prefix[..4].try_into().unwrap()) as usize;
            let Some((payload, remaining)) = body.split_at_checked(len) else {
                break;
            };
            if face_hash(payload) == prefix[4..]
                && let Some(record) = decode(payload)
            {
                records.push(record);
            }
            rest = remaining;
        }
        Ok(records)
    }

    /// CPU-only stage. May run on a worker while the adapter is requested.
    pub fn load(&self, strikes: &[Strike]) -> io::Result<WarmSet> {
        Ok(self.read_pack()?.select(strikes))
    }

    /// Read and verify the bounded pack while the device and viewport are still
    /// unknown. Release the file lock before consulting any font sources.
    pub fn read_pack(&self) -> io::Result<WarmPack> {
        let start = Instant::now();
        let _lock = self.lock()?;
        Ok(WarmPack {
            records: self.records()?,
            read_time: start.elapsed(),
        })
    }

    fn save(&self, live: Vec<Arc<Record>>) -> io::Result<()> {
        let _lock = self.lock()?;
        let mut unique: HashMap<_, _> = self
            .records()?
            .into_iter()
            .map(|g| (g.record.key.clone(), g))
            .collect();
        let mut active = std::collections::HashSet::new();
        let mut used_consumer = [false; 2];
        let sampled: Vec<_> = live
            .into_iter()
            .filter_map(|record| {
                let delta = record.pending.load(Ordering::Relaxed);
                if delta == 0 || !replayable(&record.key) {
                    return None;
                }
                active.insert(record.key.strike);
                used_consumer[consumer(&record.key)] = true;
                Some((record, delta))
            })
            .collect();
        if sampled.is_empty() {
            return Ok(());
        }
        // Age glyphs on their own strike's clock, abandoned strikes on their consumer's.
        for g in unique.values_mut() {
            if active.contains(&g.record.key.strike) {
                g.idle += 1;
                g.strike_idle = 0;
            } else if used_consumer[consumer(&g.record.key)] {
                g.strike_idle += 1;
            }
        }
        for (record, delta) in &sampled {
            let g = unique
                .entry(record.key.clone())
                .or_insert_with(|| SavedGlyph {
                    record: record.clone(),
                    count: 0,
                    idle: 0,
                    strike_idle: 0,
                });
            g.idle = 0;
            g.count = g.count.saturating_add(*delta);
        }
        unique.retain(|_, g| {
            if g.idle != 0 && active.contains(&g.record.key.strike) {
                g.count = g.count.div_ceil(2);
            }
            g.idle < EXPIRE_AFTER && g.strike_idle < STRIKE_EXPIRE_AFTER
        });
        let mut ranked: Vec<_> = unique.into_values().collect();
        ranked.sort_unstable_by(|a, b| {
            (a.idle, Reverse(a.count), &a.record.key).cmp(&(
                b.idle,
                Reverse(b.count),
                &b.record.key,
            ))
        });
        // Interleave each strike's ranked list. A second window's prompt keeps
        // its share even if the writer's own strike has much higher counts.
        // Admit all active rounds before the remaining inactive rounds.
        let mut ranks = HashMap::new();
        let mut rounds: Vec<_> = ranked
            .into_iter()
            .map(|g| {
                let strike = g.record.key.strike;
                let next = ranks.entry(strike).or_insert(0usize);
                let priority = (!active.contains(&strike), *next);
                *next += 1;
                (priority, g)
            })
            .collect();
        rounds.sort_by_key(|(priority, _)| *priority);
        let mut counts = HashMap::new();
        let mut sizes = [0; 2];
        let mut totals = [0; 2];
        let temp = self.path.join(TEMP);
        let mut file = private::create_cache_file(&temp)?;
        let result = (|| {
            for (_, glyph) in rounds {
                let r = &glyph.record;
                let client = consumer(&r.key);
                let count = counts.entry((r.key.strike, client)).or_insert(0);
                if *count >= PER_STRIKE
                    || totals[client] >= PER_CONSUMER
                    || r.bitmap.pixels.len() + 36 > PACK_BYTES / 2 - sizes[client]
                {
                    continue;
                }
                let payload = encode(&glyph)?;
                let len = payload.len() + 36;
                if len > PACK_BYTES / 2 - sizes[client] {
                    continue;
                }
                file.write_all(&(payload.len() as u32).to_le_bytes())?;
                file.write_all(&face_hash(&payload))?;
                file.write_all(&payload)?;
                sizes[client] += len;
                totals[client] += 1;
                *count += 1;
            }
            file.sync_all()?;
            drop(file);
            fs::rename(&temp, self.path.join(PACK))
        })();
        if result.is_err() {
            fs::remove_file(temp)?;
        } else {
            for (record, delta) in sampled {
                record.pending.fetch_sub(delta, Ordering::Relaxed);
            }
        }
        result
    }
}

/// Verified records awaiting the first frame's exact device-dependent strikes.
pub struct WarmPack {
    records: Vec<SavedGlyph>,
    read_time: Duration,
}

impl WarmPack {
    /// Filter before dividing the upload budget between terminal and page.
    pub fn select(self, strikes: &[Strike]) -> WarmSet {
        let start = Instant::now();
        let mut records = self.records;
        records.retain(|r| strikes.contains(&r.record.key.strike));
        records.sort_by_key(|r| (r.strike_idle, r.idle, Reverse(r.count)));
        let mixed = records.iter().any(|r| consumer(&r.record.key) == 1)
            && records.iter().any(|r| consumer(&r.record.key) == 0);
        let shares = if mixed { 2 } else { 1 };
        let mut bytes = [0; 2];
        let mut glyphs = [0; 2];
        records.retain(|r| {
            let i = consumer(&r.record.key);
            if glyphs[i] >= PRELOAD_GLYPHS / shares
                || r.record.bitmap.pixels.len() > PRELOAD_BYTES / shares - bytes[i]
            {
                return false;
            }
            glyphs[i] += 1;
            bytes[i] += r.record.bitmap.pixels.len();
            true
        });
        WarmSet {
            records,
            read_time: self.read_time + start.elapsed(),
        }
    }
}

pub struct WarmSet {
    records: Vec<SavedGlyph>,
    pub read_time: Duration,
}
pub struct PreloadReport {
    pub loaded: usize,
    pub full: usize,
    pub read_time: Duration,
    pub upload_time: Duration,
}

impl WarmSet {
    /// Discard entries whose resolved fallback changed since the last launch.
    pub fn retain(&mut self, mut valid: impl FnMut(&GlyphKey) -> bool) {
        self.records.retain(|r| valid(&r.record.key));
    }

    /// Queue validated images before the first begin_frame.
    pub fn upload(
        self,
        device: &wgpu::Device,
        cache: &mut GlyphCache,
    ) -> Result<PreloadReport, CacheError> {
        cache.check(device)?;
        let start = Instant::now();
        let (mut loaded, mut full) = (0, 0);
        for glyph in self.records {
            let r = Arc::try_unwrap(glyph.record)
                .ok()
                .expect("warm set owns the decoded record");
            match cache.upload((*r.key).clone(), r.bitmap, glyph.count) {
                Ok(_) => loaded += 1,
                Err(CacheError::Full) => full += 1,
                Err(e) => return Err(e),
            }
        }
        Ok(PreloadReport {
            loaded,
            full,
            read_time: self.read_time,
            upload_time: start.elapsed(),
        })
    }
}

/// Weak references let the worker sample hits without an I/O lock in the
/// drawing path. Evicted bitmaps are freed as soon as an ongoing save ends.
pub(crate) struct Writer {
    entries: Arc<Mutex<Vec<Weak<Record>>>>,
    stop: mpsc::Sender<()>,
    worker: thread::JoinHandle<io::Result<()>>,
}
impl Writer {
    fn start(store: DiskStore, period: Duration) -> io::Result<Self> {
        let entries = Arc::new(Mutex::new(Vec::<Weak<Record>>::new()));
        let reader = entries.clone();
        let (stop, rx) = mpsc::channel();
        let worker = thread::Builder::new()
            .name("xiu glyph persistence".into())
            .spawn(move || {
                loop {
                    let ending = !matches!(
                        rx.recv_timeout(period),
                        Err(mpsc::RecvTimeoutError::Timeout)
                    );
                    let snapshot = reader
                        .lock()
                        .unwrap()
                        .iter()
                        .filter_map(Weak::upgrade)
                        .collect();
                    let result = store.save(snapshot);
                    if ending {
                        return result;
                    }
                    if let Err(error) = result {
                        log::warn!("glyph cache checkpoint failed: {error}");
                    }
                }
            })?;
        Ok(Self {
            entries,
            stop,
            worker,
        })
    }
    pub(crate) fn track(&self, record: &Arc<Record>) {
        if !replayable(&record.key) {
            return;
        }
        let mut entries = self.entries.lock().unwrap();
        if entries.len() >= 8192 && entries.len() == entries.capacity() {
            entries.retain(|r| r.strong_count() != 0);
            // With many live pages, reclaiming just one dead entry would
            // otherwise rescan the whole list on the next allocation.
            let headroom = entries.len() / 2;
            entries.reserve(headroom);
        }
        entries.push(Arc::downgrade(record));
    }
    fn finish(self) -> io::Result<()> {
        let _ = self.stop.send(());
        self.worker
            .join()
            .map_err(|_| io::Error::other("glyph cache worker panicked"))?
    }
}

impl GlyphCache {
    /// Start periodic checkpoints. Drop saves and joins, or use finish_persistence
    /// on graceful shutdown to observe the final write result.
    pub fn enable_persistence(&mut self, store: DiskStore) -> io::Result<()> {
        self.finish_persistence()?;
        let writer = Writer::start(store, SAVE_PERIOD)?;
        for r in self.residents() {
            writer.track(r);
        }
        self.writer = Some(writer);
        Ok(())
    }
    pub fn finish_persistence(&mut self) -> io::Result<()> {
        self.writer.take().map_or(Ok(()), Writer::finish)
    }
}
impl Drop for GlyphCache {
    fn drop(&mut self) {
        if let Err(error) = self.finish_persistence() {
            log::warn!("final glyph cache save failed: {error}");
        }
    }
}
