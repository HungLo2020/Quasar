use quasar_world::*;
use serde_json::json;

fn exercise(store: impl CellStore) {
    let mut p = Persistence::new(JsonCodec::<serde_json::Value>::default(), store);
    assert!(p.load("overworld", Cell::column(0, 0)).unwrap().is_none());
    let cells = [
        (Cell::column(5, -3), json!({"blocks": [1, 2, 3]})),
        (Cell::column(-7, 2), json!({"blocks": []})),
        (Cell::column(0, 0), json!({"biome": "plains"})),
    ];
    assert_eq!(
        p.save_all("overworld", cells.iter().map(|(c, d)| (*c, d)))
            .unwrap(),
        3
    );
    p.save("the_nether", Cell::column(1, 1), &json!(null))
        .unwrap();
    assert_eq!(
        p.store.cells("overworld").unwrap(),
        vec![Cell::column(-7, 2), Cell::column(0, 0), Cell::column(5, -3)]
    );
    assert_eq!(p.store.cells("the_nether").unwrap().len(), 1);
    assert_eq!(p.store.cells("the_end").unwrap(), vec![]);
    assert_eq!(
        p.load("overworld", Cell::column(5, -3)).unwrap(),
        Some(json!({"blocks": [1, 2, 3]}))
    );
    let generated = p
        .load_or(
            "overworld",
            Cell::column(9, 9),
            |c| json!({"generated": c.x}),
        )
        .unwrap();
    assert_eq!(generated, json!({"generated": 9}));
    assert!(p.store.delete("overworld", Cell::column(0, 0)).unwrap());
    assert!(!p.store.delete("overworld", Cell::column(0, 0)).unwrap());
    p.store
        .write("overworld", Cell::column(2, 2), b"{not json")
        .unwrap();
    assert!(matches!(
        p.load("overworld", Cell::column(2, 2)),
        Err(StoreError::Corrupt { .. })
    ));
}

#[test]
fn memory_store_round_trips() {
    exercise(MemoryStore::new());
}

#[test]
fn directory_store_round_trips_and_rejects_bad_level_names() {
    let dir = tempfile::tempdir().unwrap();
    exercise(DirStore::new(dir.path()));
    assert!(dir.path().join("overworld/5.0.-3.cell").exists());
    let mut store = DirStore::new(dir.path());
    for bad in ["", "..", "a/b", "../escape"] {
        assert!(matches!(
            store.write(bad, Cell::default(), b"x"),
            Err(StoreError::BadLevelName(_))
        ));
    }
    // Stray files are ignored by listings.
    std::fs::write(dir.path().join("overworld/notes.txt"), "hi").unwrap();
    assert_eq!(store.cells("overworld").unwrap().len(), 3);
}

#[test]
fn region_store_round_trips_and_packs_cells() {
    let dir = tempfile::tempdir().unwrap();
    exercise(RegionStore::new(dir.path()));
    // Three cells in three regions of 32 x 32 columns, plus the nether's.
    let files: Vec<_> = std::fs::read_dir(dir.path().join("overworld"))
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    assert!(files.contains(&"r.0.0.-1.qreg".to_owned()), "{files:?}");
    assert!(files.iter().all(|f| f.ends_with(".qreg")), "{files:?}");
    // A reopened store reads the same files.
    let store = RegionStore::new(dir.path());
    assert_eq!(
        store.cells("overworld").unwrap(),
        vec![Cell::column(-7, 2), Cell::column(2, 2), Cell::column(5, -3)]
    );
}

#[test]
fn region_store_relocates_growing_cells_reuses_space_and_overflows() {
    let dir = tempfile::tempdir().unwrap();
    let shape = RegionShape { x: 4, y: 2, z: 4 };
    let mut store = RegionStore::with_shape(dir.path(), shape, 256);
    store.set_max_in_region(2000);
    let region = dir.path().join("l/r.0.0.0.qreg");
    let a = Cell::new(1, 1, 3);
    let b = Cell::new(2, 0, 0);
    store.write("l", a, &[1; 100]).unwrap();
    store.write("l", b, &[2; 100]).unwrap();
    let small = std::fs::metadata(&region).unwrap().len();
    // Growing `a` past its sector moves it; `b` is untouched.
    store.write("l", a, &[3; 600]).unwrap();
    assert_eq!(store.read("l", a).unwrap(), Some(vec![3; 600]));
    assert_eq!(store.read("l", b).unwrap(), Some(vec![2; 100]));
    let grown = std::fs::metadata(&region).unwrap().len();
    assert!(grown > small);
    // Rewriting many times reuses freed sectors instead of growing forever.
    for i in 0..50u8 {
        store.write("l", b, &[i; 100]).unwrap();
        store.write("l", a, &[i; 600]).unwrap();
    }
    assert!(std::fs::metadata(&region).unwrap().len() <= grown + 4 * 256);
    // Too big for the region: an overflow file, gone again when it shrinks.
    let overflow = dir.path().join("l/c.1.1.3.qcell");
    store.write("l", a, &[7; 5000]).unwrap();
    assert!(overflow.exists());
    assert_eq!(store.read("l", a).unwrap(), Some(vec![7; 5000]));
    store.write("l", a, &[8; 10]).unwrap();
    store.sync().unwrap();
    assert!(!overflow.exists());
    assert_eq!(store.read("l", a).unwrap(), Some(vec![8; 10]));
    assert!(store.timestamp("l", a).unwrap().unwrap() > 1_600_000_000);
    assert_eq!(store.timestamp("l", Cell::new(0, 0, 0)).unwrap(), None);
    // Negative cells land in their own regions.
    store.write("l", Cell::new(-1, -1, -5), b"neg").unwrap();
    assert!(dir.path().join("l/r.-1.-1.-2.qreg").exists());
    assert_eq!(store.cells("l").unwrap(), vec![Cell::new(-1, -1, -5), a, b]);
    assert!(store.delete("l", a).unwrap());
    assert_eq!(store.read("l", a).unwrap(), None);
    store.sync().unwrap();
    // A different shape refuses the files.
    let other = RegionStore::with_shape(dir.path(), RegionShape::columns(8, 8), 256);
    let mut other = other;
    assert!(other.write("l", b, b"x").is_err());
    assert!(other.read("l", b).is_err());
    assert!(other.cells("l").is_err());
}

/// Regions of 32 cells with sectors of 256 bytes: the table takes four.
fn small_regions(dir: &std::path::Path) -> RegionStore {
    let mut store = RegionStore::with_shape(dir, RegionShape { x: 4, y: 2, z: 4 }, 256);
    store.set_max_in_region(2000);
    store
}

#[test]
fn a_damaged_region_file_is_an_error() {
    let dir = tempfile::tempdir().unwrap();
    let cell = Cell::new(0, 0, 0);
    let path = dir.path().join("l/r.0.0.0.qreg");
    small_regions(dir.path()).write("l", cell, b"land").unwrap();
    let good = std::fs::read(&path).unwrap();
    // The first sector and how many there are, in the first entry.
    for (sector, sectors) in [(u32::MAX, 2u32), (90, 1), (1, 1), (4, u32::MAX)] {
        let mut bad = good.clone();
        bad[32..36].copy_from_slice(&sector.to_le_bytes());
        bad[36..40].copy_from_slice(&sectors.to_le_bytes());
        std::fs::write(&path, bad).unwrap();
        let mut store = small_regions(dir.path());
        assert!(store.write("l", cell, b"new").is_err(), "{sector}");
        if sectors != u32::MAX {
            assert!(store.read("l", cell).is_err(), "{sector}");
        }
    }
    let mut future = good;
    future[4] = 9;
    std::fs::write(&path, future).unwrap();
    let store = small_regions(dir.path());
    assert!(store.read("l", cell).is_err() && store.cells("l").is_err());
}

#[test]
fn a_region_file_cut_short_while_it_was_made_is_empty() {
    let dir = tempfile::tempdir().unwrap();
    let cell = Cell::new(0, 0, 0);
    let path = dir.path().join("l/r.0.0.0.qreg");
    small_regions(dir.path()).write("l", cell, b"land").unwrap();
    let good = std::fs::read(&path).unwrap();
    for length in [0, 10, 32, 500] {
        std::fs::write(&path, &good[..length]).unwrap();
        let mut store = small_regions(dir.path());
        assert_eq!(store.read("l", cell).unwrap(), None);
        assert_eq!(store.cells("l").unwrap(), []);
        assert_eq!(store.timestamp("l", cell).unwrap(), None);
        store.write("l", cell, b"new").unwrap();
        assert_eq!(store.read("l", cell).unwrap(), Some(b"new".to_vec()));
    }
}

/// Puts the table of a region file back to what it was, as after a power cut
/// that lost everything since the last sync but some of the cells' data.
fn table_was_lost(path: &std::path::Path, before: &[u8]) {
    let mut now = std::fs::read(path).unwrap();
    now[..4 * 256].copy_from_slice(&before[..4 * 256]);
    std::fs::write(path, now).unwrap();
}

#[test]
fn what_was_synced_is_still_there_when_the_table_is_lost() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("l/r.0.0.0.qreg");
    let cells = [0, 1, 2, 3].map(|x| Cell::new(x, 0, 0));
    let mut store = small_regions(dir.path());
    for cell in cells {
        store.write("l", cell, &[1; 200]).unwrap();
    }
    let large = Cell::new(0, 1, 0);
    store.write("l", large, &[1; 5000]).unwrap();
    store.sync().unwrap();
    let before = std::fs::read(&path).unwrap();
    // Nothing new goes where the old data was.
    store.write("l", cells[0], &[2; 200]).unwrap();
    store.write("l", cells[1], &[2; 200]).unwrap();
    store.write("l", large, &[2; 10]).unwrap();
    table_was_lost(&path, &before);
    let after = small_regions(dir.path());
    for cell in cells {
        assert_eq!(after.read("l", cell).unwrap(), Some(vec![1; 200]));
    }
    assert_eq!(after.read("l", large).unwrap(), Some(vec![1; 5000]));
    drop(store);
}

#[test]
fn an_overflow_file_that_is_newer_than_its_entry_is_read() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("l/r.0.0.0.qreg");
    let cell = Cell::new(1, 1, 3);
    let mut store = small_regions(dir.path());
    store.write("l", cell, &[1; 5000]).unwrap();
    let before = std::fs::read(&path).unwrap();
    store.write("l", cell, &[2; 6000]).unwrap();
    table_was_lost(&path, &before);
    assert_eq!(store.read("l", cell).unwrap(), Some(vec![2; 6000]));
    // It is kept when the cell gets smaller and large again.
    store.write("l", cell, &[3; 10]).unwrap();
    store.write("l", cell, &[4; 5000]).unwrap();
    store.sync().unwrap();
    assert_eq!(store.read("l", cell).unwrap(), Some(vec![4; 5000]));
}

#[test]
fn store_worker_coalesces_reads_its_writes_and_flushes() {
    let dir = tempfile::tempdir().unwrap();
    let worker = StoreWorker::new(RegionStore::new(dir.path())).unwrap();
    let cell = Cell::column(3, 4);
    for i in 0..200u32 {
        worker.save("overworld", cell, i.to_le_bytes().to_vec());
    }
    // Read-your-writes: the newest bytes whether or not they are written.
    let loaded = worker.load("overworld", cell).wait().unwrap().unwrap();
    assert_eq!(*loaded, 199u32.to_le_bytes().to_vec());
    worker.delete("overworld", Cell::column(9, 9));
    assert_eq!(
        worker.load("overworld", Cell::column(9, 9)).wait().unwrap(),
        None
    );
    worker.flush().unwrap();
    let stats = worker.stats();
    assert_eq!(stats.pending_writes, 0);
    assert!(stats.writes + stats.coalesced == 201, "{stats:?}");
    assert!(stats.coalesced > 0 || stats.writes == 201);
    // After the flush the bytes are in the store itself.
    assert_eq!(
        RegionStore::new(dir.path())
            .read("overworld", cell)
            .unwrap(),
        Some(199u32.to_le_bytes().to_vec())
    );
    // Batched prefetch, in order; missing cells come back empty.
    let handles = worker.prefetch("overworld", [cell, Cell::column(50, 50)]);
    let results: Vec<_> = handles.into_iter().map(|h| h.wait().unwrap()).collect();
    assert_eq!(results[0].as_deref(), Some(&199u32.to_le_bytes().to_vec()));
    assert_eq!(results[1], None);
    assert_eq!(worker.cells("overworld").unwrap(), vec![cell]);
    assert!(worker.take_errors().is_empty());
    assert!(worker.is_idle());
}

#[test]
fn store_worker_reports_write_errors_to_the_tick() {
    let worker = StoreWorker::new(MemoryStore::new()).unwrap();
    worker.save("ok", Cell::default(), vec![1]);
    let dir = tempfile::tempdir().unwrap();
    let bad = StoreWorker::new(DirStore::new(dir.path())).unwrap();
    bad.save("../escape", Cell::default(), vec![1]);
    assert!(bad.flush().is_err());
    let errors = bad.take_errors();
    assert_eq!(errors.len(), 1);
    assert!(matches!(errors[0].2, StoreError::BadLevelName(_)));
    worker.flush().unwrap();
    // A pending load sees a slow store's result through its handle.
    let handle = worker.load("ok", Cell::default());
    while !handle.is_ready() {
        std::thread::yield_now();
    }
    assert_eq!(
        handle.try_take().unwrap().unwrap().as_deref(),
        Some(&vec![1])
    );
}

/// Unlike a write failure, a failed durability barrier can leave readable bytes
/// in the store. A later successful barrier must not erase the earlier error.
#[test]
fn store_worker_reports_sync_failure_and_retries_the_barrier() {
    struct SyncStore {
        inner: MemoryStore,
        durable: MemoryStore,
        sync_calls: usize,
    }

    impl CellStore for SyncStore {
        fn read(&self, level: &str, cell: Cell) -> Result<Option<Vec<u8>>, StoreError> {
            self.inner.read(level, cell)
        }

        fn write(&mut self, level: &str, cell: Cell, bytes: &[u8]) -> Result<(), StoreError> {
            self.inner.write(level, cell, bytes)
        }

        fn delete(&mut self, level: &str, cell: Cell) -> Result<bool, StoreError> {
            self.inner.delete(level, cell)
        }

        fn cells(&self, level: &str) -> Result<Vec<Cell>, StoreError> {
            self.inner.cells(level)
        }

        fn sync(&mut self) -> Result<(), StoreError> {
            self.sync_calls += 1;
            if self.sync_calls == 1 {
                return Err(std::io::Error::other("injected sync failure").into());
            }
            self.durable = self.inner.clone();
            Ok(())
        }
    }

    let worker = StoreWorker::new(SyncStore {
        inner: MemoryStore::new(),
        durable: MemoryStore::new(),
        sync_calls: 0,
    })
    .unwrap();
    let cell = Cell::column(2, 3);
    worker.save("a", cell, vec![1]);
    worker.save("b", cell, vec![2]);

    let first = worker.flush().unwrap_err();
    assert!(first.contains("injected sync failure"), "{first}");
    // The queued operations finished, but their durability barrier did not.
    worker.read_with(|store| {
        assert_eq!(store.sync_calls, 1);
        assert_eq!(store.inner.read("a", cell).unwrap(), Some(vec![1]));
        assert_eq!(store.inner.read("b", cell).unwrap(), Some(vec![2]));
        assert_eq!(store.durable.read("a", cell).unwrap(), None);
        assert_eq!(store.durable.read("b", cell).unwrap(), None);
    });

    // Even a successful retry reports the earlier error until it is collected.
    assert_eq!(worker.flush().unwrap_err(), first);
    worker.read_with(|store| {
        assert_eq!(store.sync_calls, 2);
        assert_eq!(store.durable.read("a", cell).unwrap(), Some(vec![1]));
        assert_eq!(store.durable.read("b", cell).unwrap(), Some(vec![2]));
    });
    let errors = worker.take_errors();
    assert_eq!(errors.len(), 1);
    assert!(matches!(&errors[0].2, StoreError::Io(e) if e.to_string() == "injected sync failure"));
    assert!(worker.take_errors().is_empty());

    // The worker remains usable, and flushing also covers queued deletes.
    worker.delete("a", cell);
    worker.flush().unwrap();
    worker.read_with(|store| {
        assert_eq!(store.sync_calls, 3);
        assert_eq!(store.durable.read("a", cell).unwrap(), None);
        assert_eq!(store.durable.read("b", cell).unwrap(), Some(vec![2]));
    });
    assert!(worker.take_errors().is_empty());
}

/// A store in memory that can be full, and refuses one cell.
#[derive(Default)]
struct Full {
    inner: MemoryStore,
    full: bool,
    writes: Vec<Vec<u8>>,
}

impl Full {
    fn check(&self) -> Result<(), StoreError> {
        if self.full {
            return Err(std::io::Error::other("the disk is full").into());
        }
        Ok(())
    }
}

impl CellStore for Full {
    fn read(&self, level: &str, cell: Cell) -> Result<Option<Vec<u8>>, StoreError> {
        self.inner.read(level, cell)
    }
    fn write(&mut self, level: &str, cell: Cell, bytes: &[u8]) -> Result<(), StoreError> {
        self.check()?;
        self.writes.push(bytes.to_vec());
        self.inner.write(level, cell, bytes)
    }
    fn delete(&mut self, level: &str, cell: Cell) -> Result<bool, StoreError> {
        self.check()?;
        self.inner.delete(level, cell)
    }
    fn cells(&self, level: &str) -> Result<Vec<Cell>, StoreError> {
        self.inner.cells(level)
    }
}

#[test]
fn failed_writes_are_kept_and_tried_again() {
    for options in [WorkerOptions::default(), WorkerOptions::ORDERED] {
        let worker = StoreWorker::with_options(Full::default(), "full", options).unwrap();
        let [a, b, c] = [1, 2, 3].map(|x| Cell::column(x, 0));
        worker.save("l", b, vec![0]);
        worker.flush().unwrap();
        worker.with_store(|store| store.full = true);
        worker.save("l", a, vec![1]);
        worker.save_value("l", c, 7u8, |v| vec![*v]);
        worker.delete("l", b);
        assert!(worker.flush().unwrap_err().contains("the disk is full"));
        // Reading the errors doesn't make the next flush a success.
        assert_eq!(worker.take_errors().len(), 3);
        worker.flush().unwrap_err();
        worker.take_errors();
        let failed = [a, b, c].map(|cell| ("l".to_owned(), cell));
        assert_eq!(worker.failed_writes(), failed);

        // What was written is what is read.
        let read = |cell| worker.load("l", cell).wait().unwrap();
        assert_eq!((read(a).as_deref(), read(b)), (Some(&vec![1]), None));
        let value = worker.read_now("l", c).unwrap().unwrap();
        assert_eq!(value.value::<u8>().as_deref(), Some(&7));
        assert_eq!(worker.cells("l").unwrap(), [a, c]);

        // Only the newest one is tried again.
        worker.save("l", a, vec![2]);
        assert!(worker.flush().is_err());
        worker.take_errors();
        worker.save("l", a, vec![3]);
        worker.with_store(|store| {
            store.full = false;
            store.writes.clear();
        });
        worker.flush().unwrap_err();
        worker.take_errors();
        worker.flush().unwrap();
        assert!(worker.failed_writes().is_empty());
        worker.read_with(|store| assert!(!store.writes.contains(&vec![1]), "{:?}", store.writes));
        assert_eq!(read(a).as_deref(), Some(&vec![3]));
        assert_eq!(worker.cells("l").unwrap(), [a, c]);

        // They can be given up, and tried again without waiting.
        worker.with_store(|store| store.full = true);
        worker.save("l", a, vec![4]);
        worker.save("l", b, vec![4]);
        worker.flush().unwrap_err();
        worker.forget_failed();
        worker.take_errors();
        worker.flush().unwrap();
        assert_eq!(read(a).as_deref(), Some(&vec![3]));
        worker.save("l", a, vec![5]);
        worker.flush().unwrap_err();
        worker.with_store(|store| store.full = false);
        worker.retry_failed();
        worker.with_store(|store| assert_eq!(store.writes.last(), Some(&vec![5])));
    }
}

#[test]
fn failed_writes_at_equal_coordinates_in_different_levels_stay_independent() {
    for options in [WorkerOptions::default(), WorkerOptions::ORDERED] {
        let worker = StoreWorker::with_options(Full::default(), "full", options).unwrap();
        let cell = Cell::column(3, 4);
        worker.save("a", cell, vec![0]);
        worker.save("b", cell, vec![1]);
        worker.flush().unwrap();
        worker.with_store(|store| store.full = true);

        worker.save("a", cell, vec![2]);
        worker.delete("b", cell);
        worker.flush().unwrap_err();
        assert_eq!(worker.take_errors().len(), 2);
        let failed = vec![("a".to_owned(), cell), ("b".to_owned(), cell)];
        assert_eq!(worker.failed_writes(), failed);
        assert_eq!(
            worker.load("a", cell).wait().unwrap().as_deref(),
            Some(&vec![2])
        );
        assert!(worker.load("b", cell).wait().unwrap().is_none());

        // Superseding a failed write in one level must not discard another
        // level's failed delete at the same coordinates.
        worker.save("a", cell, vec![3]);
        worker.with_store(|store| store.full = false);
        worker.flush().unwrap_err();
        worker.take_errors();
        worker.flush().unwrap();

        assert!(worker.failed_writes().is_empty());
        worker.read_with(|store| {
            assert_eq!(store.inner.read("a", cell).unwrap(), Some(vec![3]));
            assert_eq!(store.inner.read("b", cell).unwrap(), None);
            assert!(!store.writes.contains(&vec![2]), "{:?}", store.writes);
        });
    }
}

#[test]
fn a_write_that_can_never_work_is_not_kept() {
    let dir = tempfile::tempdir().unwrap();
    let worker = StoreWorker::new(DirStore::new(dir.path())).unwrap();
    worker.save("../escape", Cell::default(), vec![1]);
    worker.save_with("l", Cell::default(), || panic!("no bytes"));
    worker.flush().unwrap_err();
    assert_eq!(worker.take_errors().len(), 2);
    assert!(worker.failed_writes().is_empty());
    worker.flush().unwrap();
}

#[test]
fn a_position_is_in_a_cell() {
    assert_eq!(
        Cell::containing([-0.5, 70.0, 33.0], 16.0, Neighborhood::Columns),
        Cell::column(-1, 2)
    );
}

type Log = std::sync::Arc<std::sync::Mutex<Vec<String>>>;
type Gate = std::sync::Arc<(std::sync::Mutex<bool>, std::sync::Condvar)>;

/// A store that logs every call and can hold the worker inside a write.
struct LoggingStore {
    inner: MemoryStore,
    log: Log,
    gate: Gate,
}

impl CellStore for LoggingStore {
    fn read(&self, level: &str, cell: Cell) -> Result<Option<Vec<u8>>, StoreError> {
        self.log.lock().unwrap().push(format!("read {level}"));
        self.inner.read(level, cell)
    }
    fn write(&mut self, level: &str, cell: Cell, bytes: &[u8]) -> Result<(), StoreError> {
        let (open, cv) = &*self.gate;
        let mut open = open.lock().unwrap();
        while !*open {
            open = cv.wait(open).unwrap();
        }
        drop(open);
        self.log
            .lock()
            .unwrap()
            .push(format!("write {level} {:?}", bytes));
        self.inner.write(level, cell, bytes)
    }
    fn delete(&mut self, level: &str, cell: Cell) -> Result<bool, StoreError> {
        self.log.lock().unwrap().push(format!("delete {level}"));
        self.inner.delete(level, cell)
    }
    fn cells(&self, level: &str) -> Result<Vec<Cell>, StoreError> {
        self.inner.cells(level)
    }
}

fn logging_store() -> (LoggingStore, Log, Gate) {
    let log = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let gate = std::sync::Arc::new((std::sync::Mutex::new(false), std::sync::Condvar::new()));
    (
        LoggingStore {
            inner: MemoryStore::new(),
            log: log.clone(),
            gate: gate.clone(),
        },
        log,
        gate,
    )
}

fn open(gate: &(std::sync::Mutex<bool>, std::sync::Condvar)) {
    *gate.0.lock().unwrap() = true;
    gate.1.notify_all();
}

#[test]
fn store_worker_encodes_on_the_worker_and_reads_back_values() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let (store, log, gate) = logging_store();
    let worker = StoreWorker::new(store).unwrap();
    let encodes = std::sync::Arc::new(AtomicUsize::new(0));
    let tick = std::thread::current().id();
    // Holds the worker inside its first write so the rest stays waiting.
    worker.save("hold", Cell::default(), vec![0]);
    let counter = encodes.clone();
    worker.save_value(
        "l",
        Cell::column(1, 2),
        vec![7u8, 8],
        move |snapshot: &Vec<u8>| {
            assert_ne!(std::thread::current().id(), tick, "encoded on the tick");
            counter.fetch_add(1, Ordering::SeqCst);
            snapshot.iter().map(|b| b * 2).collect()
        },
    );
    // Read-your-writes hands back the snapshot, not encoded bytes.
    let loaded = worker
        .load("l", Cell::column(1, 2))
        .wait_loaded()
        .unwrap()
        .unwrap();
    assert!(loaded.is_pending());
    assert_eq!(*loaded.value::<Vec<u8>>().unwrap(), vec![7, 8]);
    assert!(loaded.value::<String>().is_none());
    assert_eq!(encodes.load(Ordering::SeqCst), 0);
    open(&gate);
    worker.flush().unwrap();
    // The worker built the bytes once; the held Loaded shares them.
    assert_eq!(encodes.load(Ordering::SeqCst), 1);
    assert_eq!(*loaded.bytes(), vec![14, 16]);
    assert_eq!(encodes.load(Ordering::SeqCst), 1);
    assert!(log.lock().unwrap().contains(&"write l [14, 16]".to_owned()));
    // A plain deferred write reads back as bytes through `wait`.
    worker.save_with("l", Cell::column(3, 3), || vec![42]);
    assert_eq!(
        worker
            .load("l", Cell::column(3, 3))
            .wait()
            .unwrap()
            .as_deref(),
        Some(&vec![42])
    );
}

#[test]
fn ordered_store_worker_applies_every_write_in_submission_order() {
    let (store, log, gate) = logging_store();
    let worker = StoreWorker::with_options(store, "ordered", WorkerOptions::ORDERED).unwrap();
    let a = Cell::column(0, 0);
    let b = Cell::column(1, 0);
    worker.save("a", a, vec![1]);
    worker.save("b", b, vec![1]);
    worker.save("a", a, vec![2]);
    // Read-your-writes still sees the newest waiting write.
    assert_eq!(
        worker.load("a", a).wait().unwrap().as_deref(),
        Some(&vec![2])
    );
    // A load of an unwritten cell waits behind the writes queued before it.
    let other = worker.load("c", a);
    worker.delete("b", b);
    worker.save("a", a, vec![3]);
    assert_eq!(worker.stats().pending_writes, 5);
    open(&gate);
    assert_eq!(other.wait().unwrap(), None);
    worker.flush().unwrap();
    assert_eq!(
        *log.lock().unwrap(),
        [
            "write a [1]",
            "write b [1]",
            "write a [2]",
            "read c",
            "delete b",
            "write a [3]"
        ]
    );
    let stats = worker.stats();
    assert_eq!((stats.writes, stats.coalesced), (5, 0));
    assert_eq!(
        worker.load("a", a).wait().unwrap().as_deref(),
        Some(&vec![3])
    );
}

#[test]
fn store_worker_peeks_waiting_writes_and_reads_on_caller_threads() {
    let (store, log, gate) = logging_store();
    let worker = std::sync::Arc::new(StoreWorker::new(store).unwrap());
    let (a, b, c) = (Cell::column(0, 0), Cell::column(1, 0), Cell::column(2, 0));
    // The worker is held inside this write: it is being written, still
    // visible as pending.
    worker.save("l", a, vec![1]);
    while worker.stats().pending_writes != 1 || worker.pending("l", a).is_none() {
        std::thread::yield_now();
    }
    worker.save("l", b, vec![2]);
    worker.delete("l", c);
    let bytes = |p: Option<Option<Loaded>>| p.map(|l| l.map(|l| l.bytes().to_vec()));
    assert_eq!(bytes(worker.pending("l", a)), Some(Some(vec![1])));
    assert_eq!(bytes(worker.pending("l", b)), Some(Some(vec![2])));
    assert_eq!(bytes(worker.pending("l", c)), Some(None));
    assert_eq!(bytes(worker.pending("l", Cell::column(9, 9))), None);
    // Peeking and read_now of a waiting write never touch the store.
    assert_eq!(
        worker.read_now("l", b).unwrap().map(|l| l.bytes().to_vec()),
        Some(vec![2])
    );
    assert!(worker.read_now("l", c).unwrap().is_none());
    assert!(!log.lock().unwrap().iter().any(|l| l.starts_with("read")));
    // A read of a cell nothing waits for runs on the caller's thread once
    // the write in progress is done; it never sees it half done.
    let reader = {
        let worker = worker.clone();
        std::thread::spawn(move || worker.read_now("l", Cell::column(9, 9)).unwrap())
    };
    open(&gate);
    assert!(reader.join().unwrap().is_none());
    worker.flush().unwrap();
    assert_eq!(worker.pending("l", a).map(|_| ()), None);
    // Many threads read the store at once.
    let readers: Vec<_> = (0..4)
        .map(|_| {
            let worker = worker.clone();
            std::thread::spawn(move || {
                (0..100)
                    .map(|_| worker.read_now("l", b).unwrap().unwrap().bytes().to_vec())
                    .all(|bytes| bytes == [2])
            })
        })
        .collect();
    assert!(readers.into_iter().all(|r| r.join().unwrap()));
    assert!(worker.read_with(|store| store.read("l", a).unwrap()) == Some(vec![1]));
    assert!(worker.read_now("l", c).unwrap().is_none());
}

/// Panics when asked for the level "bad".
struct Fragile(MemoryStore);

impl CellStore for Fragile {
    fn read(&self, level: &str, cell: Cell) -> Result<Option<Vec<u8>>, StoreError> {
        assert_ne!(level, "bad", "reading");
        self.0.read(level, cell)
    }
    fn write(&mut self, level: &str, cell: Cell, bytes: &[u8]) -> Result<(), StoreError> {
        assert_ne!(level, "bad", "writing");
        self.0.write(level, cell, bytes)
    }
    fn delete(&mut self, level: &str, cell: Cell) -> Result<bool, StoreError> {
        self.0.delete(level, cell)
    }
    fn cells(&self, level: &str) -> Result<Vec<Cell>, StoreError> {
        assert_ne!(level, "bad", "listing");
        self.0.cells(level)
    }
}

#[test]
fn a_panic_on_the_worker_is_an_error_and_it_goes_on() {
    use std::panic::{AssertUnwindSafe, catch_unwind};
    let worker = StoreWorker::new(Fragile(MemoryStore::new())).unwrap();
    let cell = Cell::default();
    worker.save_with("l", cell, || panic!("no {}", "snapshot"));
    let error = worker.flush().unwrap_err();
    assert!(error.contains("no snapshot"), "{error}");
    worker.save("bad", cell, vec![1]);
    assert!(worker.load("bad", Cell::column(1, 0)).wait().is_err());
    assert!(catch_unwind(AssertUnwindSafe(|| worker.cells("bad"))).is_err());
    assert!(worker.flush().is_err());
    let failed: Vec<String> = worker.take_errors().into_iter().map(|e| e.0).collect();
    assert_eq!(failed, ["l", "bad"]);
    // Nothing was written for a cell without bytes, and all else works.
    assert!(worker.read_now("l", cell).unwrap().is_none());
    worker.save("l", cell, vec![2]);
    assert!(worker.flush().is_err(), "the bad cell still fails");
    worker.take_errors();
    worker.forget_failed();
    worker.flush().unwrap();
    assert_eq!(worker.cells("l").unwrap(), [cell]);
}
