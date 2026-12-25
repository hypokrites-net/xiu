use super::*;
use crate::tests::{key, record};
use std::sync::{Barrier, atomic::AtomicUsize};

struct Scratch(PathBuf);
impl Scratch {
    fn new() -> Self {
        static ID: AtomicUsize = AtomicUsize::new(0);
        let path = env::temp_dir().join(format!(
            "xiu-glyphs-{}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
            ID.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
    fn store(&self) -> DiskStore {
        DiskStore::open(&self.0).unwrap()
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
fn disk_round_trip_rejects_damage_foreign_versions_and_changed_faces() {
    let scratch = Scratch::new();
    let store = scratch.store();
    let source = record(15, 11, 13, 19);
    let strike = source.key.strike;
    let save = || store.save(vec![record(15, 11, 13, 19)]).unwrap();
    let load = || store.load(&[strike]).unwrap().records;
    save();
    let path = store.path.join(PACK);
    let original = fs::read(&path).unwrap();
    assert_eq!(load()[0].record.bitmap, source.bitmap);
    assert_eq!(load()[0].count, 11);
    assert!(
        store
            .load(&[Strike {
                face_hash: face_hash(b"replaced font"),
                ..strike
            }])
            .unwrap()
            .records
            .is_empty()
    );
    let mut damaged = original.clone();
    *damaged.last_mut().unwrap() ^= 1;
    let mut foreign = original.clone();
    // Preserve both the checksumming and framing of a foreign pack format.
    let field = format!("\"version\":{PACK_VERSION}");
    let at = foreign
        .windows(field.len())
        .position(|s| s == field.as_bytes())
        .unwrap();
    foreign[at + field.len() - 1] = b'0';
    let digest = face_hash(&foreign[36..]);
    foreign[4..36].copy_from_slice(&digest);
    for broken in [damaged, original[..original.len() - 1].to_vec(), foreign] {
        fs::write(&path, broken).unwrap();
        assert!(load().is_empty());
        save();
        assert_eq!(fs::read(&path).unwrap(), original);
    }
}

#[test]
fn two_writers_merge_and_recover_an_interrupted_temp() {
    let scratch = Scratch::new();
    let store = scratch.store();
    fs::write(store.path.join(TEMP), b"incomplete").unwrap();
    let barrier = Barrier::new(2);
    thread::scope(|scope| {
        for id in [1, 2] {
            let independent = scratch.store();
            let start = &barrier;
            scope.spawn(move || {
                start.wait();
                independent.save(vec![record(id, id, 8, 16)]).unwrap();
            });
        }
    });
    let loaded = store.load(&[key(0).strike]).unwrap();
    let mut keys: Vec<_> = loaded
        .records
        .iter()
        .map(|g| g.record.key.glyph.clone())
        .collect();
    keys.sort();
    assert_eq!(keys, [Glyph::Font(1), Glyph::Font(2)]);
    assert!(!store.path.join(TEMP).exists());
}

#[test]
fn persistence_ranks_each_strike_and_bounds_file_and_preload() {
    let scratch = Scratch::new();
    let store = scratch.store();
    let mut entries = Vec::new();
    let mut strikes = Vec::new();
    for group in 0..3 {
        for id in 0..100 {
            let mut r = Arc::try_unwrap(record(id, id + 1, 80, 80)).ok().unwrap();
            Arc::make_mut(&mut r.key).strike.face_index = group;
            if id == 0 {
                strikes.push(r.key.strike);
            }
            entries.push(Arc::new(r));
        }
    }
    store.save(entries).unwrap();
    let loaded = store.load(&strikes).unwrap();
    assert_eq!(loaded.records.len(), 128);
    assert!(loaded.records.iter().all(|r| r.count >= 58));
    assert!(
        loaded
            .records
            .iter()
            .map(|r| r.record.bitmap.pixels.len())
            .sum::<usize>()
            <= PRELOAD_BYTES
    );
    assert!(fs::metadata(store.path.join(PACK)).unwrap().len() <= PACK_BYTES as u64);
    let one = store.load(&strikes[..1]).unwrap();
    assert!(!one.records.is_empty() && one.records.len() <= PER_STRIKE);
    eprintln!(
        "{} warm glyphs / {} pixel bytes read and verified in {:?}",
        loaded.records.len(),
        loaded
            .records
            .iter()
            .map(|r| r.record.bitmap.pixels.len())
            .sum::<usize>(),
        loaded.read_time
    );
}

#[test]
fn new_strike_warms_immediately_and_only_its_own_checkpoints_age_records() {
    let scratch = Scratch::new();
    let store = scratch.store();
    let mut old = Vec::new();
    for face in 0..2 {
        for id in 0..PER_STRIKE {
            let mut r = record(id as u32, 100_000, 8, 8);
            Arc::make_mut(&mut Arc::get_mut(&mut r).unwrap().key)
                .strike
                .face_index = face;
            old.push(r);
        }
    }
    store.save(old.clone()).unwrap();
    let first_strike = old[0].key.strike;
    let mut fresh = record(1, 1, 8, 8);
    Arc::make_mut(&mut Arc::get_mut(&mut fresh).unwrap().key)
        .strike
        .face_hash = face_hash(b"updated face");
    let strike = fresh.key.strike;
    // The old bitmaps are still resident. Unsampled hits from the old zoom
    // compete with the first draw at the new zoom in this very checkpoint.
    for r in &old {
        r.pending.store(1, Ordering::Relaxed);
    }
    old.push(fresh.clone());
    store.save(old.clone()).unwrap();
    assert_eq!(store.load(&[strike]).unwrap().records.len(), 1);
    let other_process = scratch.store();
    for _ in 0..EXPIRE_AFTER {
        fresh.pending.store(1, Ordering::Relaxed);
        other_process.save(vec![fresh.clone()]).unwrap();
    }
    assert_eq!(store.load(&[first_strike]).unwrap().records[0].idle, 0);
    for idle in 1..=EXPIRE_AFTER {
        old[0].pending.store(1, Ordering::Relaxed);
        fresh.pending.store(1, Ordering::Relaxed);
        store.save(old.clone()).unwrap();
        let mut stale = store.load(&[first_strike]).unwrap().records;
        stale.retain(|g| g.record.key != old[0].key);
        if idle < EXPIRE_AFTER {
            assert!(!stale.is_empty());
            assert_eq!(stale[0].idle, idle);
            assert_eq!(stale[0].count, 100_001u32.div_ceil(1 << idle));
        } else {
            assert!(stale.is_empty());
        }
    }
    assert_eq!(
        store.load(&[strike]).unwrap().records[0].count,
        1 + 2 * u32::from(EXPIRE_AFTER)
    );
}

#[test]
fn active_strikes_interleave_and_abandoned_strikes_expire_on_consumer_saves() {
    let scratch = Scratch::new();
    let store = scratch.store();
    let group = |face, n: usize, count| -> Vec<_> {
        (0..n)
            .map(|id| {
                let mut r = record(id as u32, count, 8, 8);
                Arc::make_mut(&mut Arc::get_mut(&mut r).unwrap().key)
                    .strike
                    .face_index = face;
                r
            })
            .collect()
    };
    let a = group(1, PER_STRIKE, 100_000);
    let b = group(2, PER_STRIKE, 100_000);
    let c = group(3, 10, 1);
    let current = c[0].key.strike;
    let abandoned = a[0].key.strike;
    store.save([a, b, c].concat()).unwrap();
    assert_eq!(store.load(&[current]).unwrap().records.len(), 10);

    for age in 1..=STRIKE_EXPIRE_AFTER {
        store.save(group(3, PER_STRIKE, 1)).unwrap();
        assert_eq!(store.load(&[current]).unwrap().records.len(), PER_STRIKE);
        let old = store.load(&[abandoned]).unwrap();
        assert_eq!(old.records.is_empty(), age == STRIKE_EXPIRE_AFTER);
    }
}

#[test]
fn digest_only_terminal_keys_never_enter_the_writer_or_pack() {
    let scratch = Scratch::new();
    let store = scratch.store();
    let mut digest = record(1, 50_000, 8, 8);
    let k = Arc::make_mut(&mut Arc::get_mut(&mut digest).unwrap().key);
    k.strike.raster_version = crate::RasterVersion::Terminal(1);
    k.glyph = Glyph::Terminal {
        grapheme: "".into(),
        cell: [8, 8],
        source: [7; 32],
    };
    let writer = Writer::start(scratch.store(), SAVE_PERIOD).unwrap();
    writer.track(&digest);
    assert!(writer.entries.lock().unwrap().is_empty());
    writer.finish().unwrap();
    store.save(vec![digest, record(2, 1, 8, 8)]).unwrap();
    let records = store.records().unwrap();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].record.key.glyph, Glyph::Font(2));
}

#[test]
fn changing_one_rasterizer_only_invalidates_its_own_pixels() {
    use crate::RasterVersion::{Page, Terminal};
    let scratch = Scratch::new();
    let store = scratch.store();
    let page = record(1, 1, 8, 8);
    let mut terminal = record(1, 1, 8, 8);
    let key = Arc::make_mut(&mut Arc::get_mut(&mut terminal).unwrap().key);
    key.strike.raster_version = Terminal(1);
    key.glyph = Glyph::Terminal {
        source: [0; 32],
        grapheme: "$".into(),
        cell: [8, 8],
    };
    let original = key.strike;
    let strike = |raster_version| Strike {
        raster_version,
        ..original
    };
    let current = Page(crate::PAGE_RASTER_VERSION);
    store.save(vec![page, terminal]).unwrap();
    for (requested, expected) in [
        ([strike(Terminal(2)), strike(current)], current),
        // Version 1 used the rounded user values instead of normalized axes.
        ([strike(Terminal(1)), strike(Page(1))], Terminal(1)),
    ] {
        let warm = store.load(&requested).unwrap();
        assert_eq!(warm.records.len(), 1);
        assert_eq!(warm.records[0].record.key.strike.raster_version, expected);
    }
}

#[test]
fn concurrent_sessions_only_add_uses_since_their_last_checkpoint() {
    let scratch = Scratch::new();
    let store = scratch.store();
    let key = key(1);
    store.save(vec![record(1, 10, 8, 8)]).unwrap();
    let load = || store.load(&[key.strike]).unwrap().records.pop().unwrap();
    let a = load().record;
    let b = load().record;
    a.pending.store(3, Ordering::Relaxed);
    b.pending.store(8, Ordering::Relaxed);
    thread::scope(|s| {
        for r in [&a, &b] {
            let writer = scratch.store();
            s.spawn(move || writer.save(vec![r.clone()]).unwrap());
        }
    });
    store.save(vec![a]).unwrap();
    store.save(vec![b]).unwrap();
    assert_eq!(load().count, 21);
}

#[test]
fn one_strike_keeps_its_hottest_64_and_each_consumer_has_a_byte_limit() {
    let scratch = Scratch::new();
    let store = scratch.store();
    store
        .save((1..=90).map(|id| record(id, id, 8, 8)).collect())
        .unwrap();
    let warm = store.load(&[key(0).strike]).unwrap();
    assert_eq!(warm.records.len(), 64);
    assert_eq!(warm.records.last().unwrap().count, 27);
    store
        .save((100..110).map(|id| record(id, 999, 512, 512)).collect())
        .unwrap();
    let warm = store.load(&[key(0).strike]).unwrap();
    assert_eq!(
        warm.records
            .iter()
            .filter(|r| r.record.bitmap.width == 512)
            .count(),
        3
    );
    assert!(fs::metadata(store.path.join(PACK)).unwrap().len() <= PACK_BYTES as u64 / 2);
}

#[test]
fn unsafe_pack_and_directory_are_refused() {
    let scratch = Scratch::new();
    let store = scratch.store();
    let path = store.path.join(PACK);
    store.save(vec![record(1, 1, 4, 4)]).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o622)).unwrap();
    }
    #[cfg(windows)]
    {
        // Substitute a file inheriting the scratch directory's ordinary ACL.
        let other = scratch.0.join("untrusted");
        fs::copy(&path, &other).unwrap();
        fs::rename(other, &path).unwrap();
    }
    assert_eq!(
        store.load(&[key(0).strike]).err().unwrap().kind(),
        io::ErrorKind::PermissionDenied
    );
    assert_eq!(
        store.save(vec![]).unwrap_err().kind(),
        io::ErrorKind::PermissionDenied
    );
    let leaf = store.path.clone();
    drop(store);
    #[cfg(windows)]
    {
        fs::remove_dir_all(&leaf).unwrap();
        windows::create_directory_acl(&leaf, "(A;OICI;FW;;;WD)").unwrap();
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = leaf;
        fs::set_permissions(
            scratch.0.join("xiu/glyphs"),
            fs::Permissions::from_mode(0o777),
        )
        .unwrap();
    }
    assert_eq!(
        DiskStore::open(&scratch.0).err().unwrap().kind(),
        io::ErrorKind::PermissionDenied
    );
}

#[test]
fn periodic_worker_saves_while_idle_and_joins_on_exit() {
    let scratch = Scratch::new();
    let store = scratch.store();
    let r = record(4, 3, 8, 8);
    let worker = Writer::start(scratch.store(), Duration::from_millis(10)).unwrap();
    worker.track(&r);
    let timeout = Instant::now() + Duration::from_secs(5);
    while !store.path.join(PACK).exists() || store.load(&[r.key.strike]).unwrap().records.is_empty()
    {
        assert!(Instant::now() < timeout);
        thread::sleep(Duration::from_millis(5));
    }
    r.pending.fetch_add(39, Ordering::Relaxed);
    worker.finish().unwrap();
    assert_eq!(store.load(&[r.key.strike]).unwrap().records[0].count, 42);
}
