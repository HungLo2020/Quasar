//! Background IO for any [`CellStore`].
//!
//! A streaming world loads and saves many cells per second; doing that on
//! the tick thread stalls it. [`StoreWorker`] runs a store on its own
//! thread with these rules:
//!
//! * [`load`](StoreWorker::load) returns at once with a [`LoadHandle`] the
//!   game polls (or waits on). Loads go before queued writes.
//! * [`save`](StoreWorker::save) and [`delete`](StoreWorker::delete) are
//!   queued and coalesced: a newer write of a cell that is still waiting
//!   replaces the waiting one, so a cell saved many times between writes is
//!   written once.
//! * Encoding on the worker: [`save_with`](StoreWorker::save_with) and
//!   [`save_value`](StoreWorker::save_value) take a closure that builds the
//!   bytes on the worker thread (from a cheap snapshot the tick hands over),
//!   so serialising and compressing stay off the tick.
//! * Read-your-writes: a load of a cell with a write still waiting (or
//!   being written) is answered from that write, without touching the
//!   store. [`pending`](StoreWorker::pending) peeks at that write without
//!   queuing a load.
//! * Reads on the caller's threads: the store sits behind a read-write lock
//!   that the worker holds for writing while it writes, deletes, syncs or
//!   runs a [`with_store`](StoreWorker::with_store) job.
//!   [`read_now`](StoreWorker::read_now) answers from a waiting write, else
//!   reads the store on the calling thread under the read lock, so several
//!   threads read in parallel and never see a write half done;
//!   [`read_with`](StoreWorker::read_with) runs any read-only closure the
//!   same way. A write queued
//!   with [`save_value`](StoreWorker::save_value) is read back as its value
//!   ([`Loaded::value`]) without encoding; whichever side needs the bytes
//!   first builds them, once.
//! * [`WorkerOptions`] turn off coalescing and load priority for games that
//!   must apply every write in submission order (a packed format whose file
//!   layout depends on the exact write sequence).
//! * [`flush`](StoreWorker::flush) is a barrier for save points and
//!   shutdown: it returns once every write queued before it is in the store
//!   and the store has synced.
//! * Failed writes are kept for the tick to read
//!   ([`take_errors`](StoreWorker::take_errors)); failed loads come back in
//!   their handle. A panic in the store or in a closure that builds bytes
//!   is such a failure too, and the worker goes on.
//!
//! The worker is format-agnostic: a game that must read or write an
//! existing save format implements [`CellStore`] for it and gets the same
//! background IO.

use crate::cell::Cell;
use crate::store::{CellStore, StoreError};
use std::any::Any;
use std::collections::{BTreeMap, VecDeque};
use std::panic::{self, AssertUnwindSafe};
use std::sync::{
    Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError, RwLock, RwLockReadGuard,
    RwLockWriteGuard,
};
use std::thread::{self, JoinHandle};

type Key = (String, Cell);

type Encode = Box<dyn FnOnce() -> Vec<u8> + Send>;

/// Runs code of the store or the game, with a panic as an error.
fn guarded<T>(run: impl FnOnce() -> Result<T, StoreError>) -> Result<T, StoreError> {
    panic::catch_unwind(AssertUnwindSafe(run)).unwrap_or_else(|panic| {
        let text = panic.downcast_ref::<String>().map(String::as_str);
        let text = text.or(panic.downcast_ref::<&str>().copied());
        Err(other(format!("a panic: {}", text.unwrap_or("no message"))))
    })
}

fn other(text: String) -> StoreError {
    StoreError::Io(std::io::Error::other(text))
}

/// A write whose bytes are built on demand, once.
struct Deferred {
    encode: Mutex<Option<Encode>>,
    /// The bytes, or why there are none.
    bytes: OnceLock<Result<Arc<Vec<u8>>, String>>,
    value: Option<Arc<dyn Any + Send + Sync>>,
}

impl Deferred {
    fn bytes(&self) -> Result<Arc<Vec<u8>>, StoreError> {
        let bytes = self.bytes.get_or_init(|| {
            let encode = self.encode.lock().expect("deferred write").take();
            guarded(|| Ok(encode.map(|encode| encode()).unwrap_or_default()))
                .map(Arc::new)
                .map_err(|error| error.to_string())
        });
        bytes.clone().map_err(other)
    }
}

#[derive(Clone)]
enum Write {
    Bytes(Arc<Vec<u8>>),
    Deferred(Arc<Deferred>),
    Delete,
}

/// A loaded cell ([`LoadHandle::wait_loaded`]): bytes from the store or a
/// waiting [`save`](StoreWorker::save), or a waiting
/// [`save_with`](StoreWorker::save_with) /
/// [`save_value`](StoreWorker::save_value) write whose bytes may not be
/// built yet.
#[derive(Clone)]
pub struct Loaded(LoadedInner);

#[derive(Clone)]
enum LoadedInner {
    Bytes(Arc<Vec<u8>>),
    Pending(Arc<Deferred>),
}

impl Loaded {
    /// The cell's bytes. For a deferred write this builds them if neither
    /// the worker nor an earlier call has (each write is encoded once).
    ///
    /// # Panics
    ///
    /// If building them panics or did.
    pub fn bytes(&self) -> Arc<Vec<u8>> {
        self.try_bytes().unwrap_or_else(|error| panic!("{error}"))
    }

    fn try_bytes(&self) -> Result<Arc<Vec<u8>>, StoreError> {
        match &self.0 {
            LoadedInner::Bytes(bytes) => Ok(bytes.clone()),
            LoadedInner::Pending(deferred) => deferred.bytes(),
        }
    }

    /// Whether this came from a write still waiting in the worker.
    pub fn is_pending(&self) -> bool {
        matches!(self.0, LoadedInner::Pending(_))
    }

    /// The value a [`save_value`](StoreWorker::save_value) write was queued
    /// with, when this came from one and it is a `T`: the game skips
    /// decoding what it just encoded.
    pub fn value<T: Any + Send + Sync>(&self) -> Option<Arc<T>> {
        match &self.0 {
            LoadedInner::Pending(deferred) => deferred.value.clone()?.downcast().ok(),
            LoadedInner::Bytes(_) => None,
        }
    }
}

impl std::fmt::Debug for Loaded {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.0 {
            LoadedInner::Bytes(bytes) => write!(f, "Loaded::Bytes({} bytes)", bytes.len()),
            LoadedInner::Pending(deferred) => match deferred.bytes.get() {
                Some(Ok(bytes)) => write!(f, "Loaded::Pending({} bytes)", bytes.len()),
                Some(Err(error)) => write!(f, "Loaded::Pending({error})"),
                None => f.write_str("Loaded::Pending(not encoded)"),
            },
        }
    }
}

type LoadResult = Result<Option<Loaded>, StoreError>;

fn bytes_of(loaded: LoadResult) -> Result<Option<Arc<Vec<u8>>>, StoreError> {
    loaded?.map(|loaded| loaded.try_bytes()).transpose()
}

struct Slot {
    result: Mutex<Option<LoadResult>>,
    ready: Condvar,
}

/// A load in flight ([`StoreWorker::load`]).
#[derive(Clone)]
pub struct LoadHandle {
    level: String,
    cell: Cell,
    slot: Arc<Slot>,
}

impl LoadHandle {
    fn new(level: &str, cell: Cell) -> Self {
        Self {
            level: level.to_owned(),
            cell,
            slot: Arc::new(Slot {
                result: Mutex::new(None),
                ready: Condvar::new(),
            }),
        }
    }

    fn resolve(&self, result: LoadResult) {
        *self.slot.result.lock().expect("load slot") = Some(result);
        self.slot.ready.notify_all();
    }

    /// The level asked for.
    pub fn level(&self) -> &str {
        &self.level
    }

    /// The cell asked for.
    pub fn cell(&self) -> Cell {
        self.cell
    }

    /// Whether the result is in.
    pub fn is_ready(&self) -> bool {
        self.slot.result.lock().expect("load slot").is_some()
    }

    /// The result once it is in: the cell's bytes, `None` when the store
    /// has no such cell, or the store's error. Takes the result: later
    /// calls return `None`.
    pub fn try_take(&self) -> Option<Result<Option<Arc<Vec<u8>>>, StoreError>> {
        self.try_take_loaded().map(bytes_of)
    }

    /// Waits for the result and takes it.
    pub fn wait(self) -> Result<Option<Arc<Vec<u8>>>, StoreError> {
        bytes_of(self.wait_loaded())
    }

    /// Like [`try_take`](Self::try_take), but a cell answered from a
    /// deferred write comes back unencoded ([`Loaded::value`]).
    pub fn try_take_loaded(&self) -> Option<Result<Option<Loaded>, StoreError>> {
        self.slot.result.lock().expect("load slot").take()
    }

    /// Like [`wait`](Self::wait), but a cell answered from a deferred write
    /// comes back unencoded ([`Loaded::value`]).
    pub fn wait_loaded(self) -> Result<Option<Loaded>, StoreError> {
        let mut result = self.slot.result.lock().expect("load slot");
        loop {
            if let Some(result) = result.take() {
                return result;
            }
            result = self.slot.ready.wait(result).expect("load slot");
        }
    }
}

/// Counters of a [`StoreWorker`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WorkerStats {
    /// Writes and deletes that reached the store.
    pub writes: u64,
    /// Writes replaced by a newer write of the same cell before they ran.
    pub coalesced: u64,
    /// Loads that read the store.
    pub loads: u64,
    /// Loads answered from a waiting write.
    pub loads_from_pending: u64,
    /// Writes waiting now.
    pub pending_writes: usize,
    /// Loads waiting now.
    pub pending_loads: usize,
}

/// How a [`StoreWorker`] orders its work.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WorkerOptions {
    /// A newer write of a cell still waiting replaces the waiting one
    /// (default `true`). With `false` every write reaches the store, in
    /// submission order; a load still reads the newest waiting write.
    pub coalesce: bool,
    /// Loads go before queued writes (default `true`). With `false` a load
    /// waits behind the writes queued before it, so the store sees reads
    /// and writes in submission order.
    pub loads_first: bool,
}

impl Default for WorkerOptions {
    fn default() -> Self {
        Self {
            coalesce: true,
            loads_first: true,
        }
    }
}

impl WorkerOptions {
    /// Every write in submission order, loads in line with them: the store
    /// sees exactly the sequence a synchronous caller would have made
    /// (minus loads answered from waiting writes).
    pub const ORDERED: Self = Self {
        coalesce: false,
        loads_first: false,
    };
}

type Job<S> = Box<dyn FnOnce(&mut S) + Send>;

enum Op {
    /// A write; `Some` carries it (non-coalescing), `None` takes the newest
    /// from the map (coalescing). The number matches the map entry it
    /// belongs to.
    Write(Key, Option<Write>, u64),
    Load(LoadHandle),
}

struct State<S> {
    options: WorkerOptions,
    /// The newest waiting write of each cell, with its sequence number.
    writes: BTreeMap<Key, (u64, Write)>,
    queue: VecDeque<Op>,
    queued_writes: usize,
    next_seq: u64,
    loads: VecDeque<LoadHandle>,
    jobs: VecDeque<Job<S>>,
    /// Writes taken by the worker and not yet finished.
    in_flight: usize,
    /// The write the worker is applying now, readable until it is done.
    flying: Option<(Key, Write)>,
    sync_requested: u64,
    synced: u64,
    errors: Vec<(String, Cell, StoreError)>,
    stats: WorkerStats,
    shutdown: bool,
}

struct Shared<S> {
    state: Mutex<State<S>>,
    /// The store: the worker writes under the write lock, callers read
    /// under the read lock.
    store: RwLock<S>,
    /// Signals the worker.
    work: Condvar,
    /// Signals waiters (flush).
    done: Condvar,
}

impl<S> Shared<S> {
    // A store that panicked goes on with what it has.
    fn read(&self) -> RwLockReadGuard<'_, S> {
        self.store.read().unwrap_or_else(PoisonError::into_inner)
    }

    fn write(&self) -> RwLockWriteGuard<'_, S> {
        self.store.write().unwrap_or_else(PoisonError::into_inner)
    }
}

/// A [`CellStore`] run on a background thread (see the module docs).
///
/// Dropping it flushes and joins the thread. The store must be `Sync`
/// because callers may read it from any thread ([`read_now`](Self::read_now));
/// a store that isn't can keep its unshared parts behind a `Mutex`.
pub struct StoreWorker<S: CellStore + Send + Sync + 'static> {
    shared: Arc<Shared<S>>,
    thread: Option<JoinHandle<()>>,
}

impl<S: CellStore + Send + Sync + 'static> StoreWorker<S> {
    /// Moves `store` to a new thread named `quasar-store`.
    pub fn new(store: S) -> std::io::Result<Self> {
        Self::named(store, "quasar-store")
    }

    /// Like [`new`](Self::new) with a thread name.
    pub fn named(store: S, name: &str) -> std::io::Result<Self> {
        Self::with_options(store, name, WorkerOptions::default())
    }

    /// Like [`named`](Self::named) with [`WorkerOptions`].
    pub fn with_options(store: S, name: &str, options: WorkerOptions) -> std::io::Result<Self> {
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                options,
                writes: BTreeMap::new(),
                queue: VecDeque::new(),
                queued_writes: 0,
                next_seq: 0,
                loads: VecDeque::new(),
                jobs: VecDeque::new(),
                in_flight: 0,
                flying: None,
                sync_requested: 0,
                synced: 0,
                errors: Vec::new(),
                stats: WorkerStats::default(),
                shutdown: false,
            }),
            store: RwLock::new(store),
            work: Condvar::new(),
            done: Condvar::new(),
        });
        let worker = shared.clone();
        let thread = thread::Builder::new()
            .name(name.to_owned())
            .spawn(move || run(&worker))?;
        Ok(Self {
            shared,
            thread: Some(thread),
        })
    }

    fn lock(&self) -> MutexGuard<'_, State<S>> {
        self.shared.state.lock().expect("store worker")
    }

    /// The options it was made with.
    pub fn options(&self) -> WorkerOptions {
        self.lock().options
    }

    fn queue_write(&self, level: &str, cell: Cell, write: Write) {
        let mut state = self.lock();
        let key = (level.to_owned(), cell);
        let seq = state.next_seq;
        state.next_seq += 1;
        if state.options.coalesce {
            if let Some(entry) = state.writes.get_mut(&key) {
                // Keeps the first write's place in the queue.
                entry.1 = write;
                state.stats.coalesced += 1;
            } else {
                state.writes.insert(key.clone(), (seq, write));
                state.queue.push_back(Op::Write(key, None, seq));
                state.queued_writes += 1;
            }
        } else {
            state.writes.insert(key.clone(), (seq, write.clone()));
            state.queue.push_back(Op::Write(key, Some(write), seq));
            state.queued_writes += 1;
        }
        drop(state);
        self.shared.work.notify_one();
    }

    /// Queues a write of `bytes` for `cell` (replacing a write of the same
    /// cell still waiting).
    pub fn save(&self, level: &str, cell: Cell, bytes: impl Into<Arc<Vec<u8>>>) {
        self.queue_write(level, cell, Write::Bytes(bytes.into()));
    }

    /// Queues a write of `cell` whose bytes `encode` builds on the worker
    /// thread when the write runs (or earlier, if a load needs them first).
    /// Hand it a cheap snapshot so building, serialising and compressing
    /// stay off the tick.
    pub fn save_with(
        &self,
        level: &str,
        cell: Cell,
        encode: impl FnOnce() -> Vec<u8> + Send + 'static,
    ) {
        self.queue_write(
            level,
            cell,
            Write::Deferred(Arc::new(Deferred {
                encode: Mutex::new(Some(Box::new(encode))),
                bytes: OnceLock::new(),
                value: None,
            })),
        );
    }

    /// Like [`save_with`](Self::save_with), keeping `value` so a load of the
    /// cell while the write waits is answered with it ([`Loaded::value`])
    /// instead of bytes the game would decode again.
    pub fn save_value<T: Any + Send + Sync>(
        &self,
        level: &str,
        cell: Cell,
        value: impl Into<Arc<T>>,
        encode: impl FnOnce(&T) -> Vec<u8> + Send + 'static,
    ) {
        let value: Arc<T> = value.into();
        let snapshot = value.clone();
        self.queue_write(
            level,
            cell,
            Write::Deferred(Arc::new(Deferred {
                encode: Mutex::new(Some(Box::new(move || encode(&snapshot)))),
                bytes: OnceLock::new(),
                value: Some(value),
            })),
        );
    }

    /// Queues a delete of `cell` (replacing a write still waiting).
    pub fn delete(&self, level: &str, cell: Cell) {
        self.queue_write(level, cell, Write::Delete);
    }

    /// Starts loading `cell`. A cell with a write still waiting (or being
    /// written) is answered at once from the newest such write.
    pub fn load(&self, level: &str, cell: Cell) -> LoadHandle {
        let handle = LoadHandle::new(level, cell);
        let mut state = self.lock();
        let key = (level.to_owned(), cell);
        if let Some(write) = state.waiting(&key) {
            state.stats.loads_from_pending += 1;
            drop(state);
            handle.resolve(Ok(write.loaded()));
            return handle;
        }
        if state.options.loads_first {
            state.loads.push_back(handle.clone());
        } else {
            state.queue.push_back(Op::Load(handle.clone()));
        }
        drop(state);
        self.shared.work.notify_one();
        handle
    }

    /// The newest write of `cell` still waiting or being written, without
    /// queuing a load: `Some(Some(_))` is a waiting write, `Some(None)` a
    /// waiting delete, `None` nothing waiting (the store has every write of
    /// the cell queued so far).
    pub fn pending(&self, level: &str, cell: Cell) -> Option<Option<Loaded>> {
        let key = (level.to_owned(), cell);
        self.lock().waiting(&key).map(|write| write.loaded())
    }

    /// Reads `cell` now, on the calling thread: from the newest waiting
    /// write if there is one ([`pending`](Self::pending)), else from the
    /// store under its read lock, so it never sees a write half done and
    /// never waits behind queued work, only behind the one store operation
    /// running. Several threads may read at once.
    pub fn read_now(&self, level: &str, cell: Cell) -> LoadResult {
        if let Some(waiting) = self.pending(level, cell) {
            self.lock().stats.loads_from_pending += 1;
            return Ok(waiting);
        }
        self.shared
            .read()
            .read(level, cell)
            .map(|bytes| bytes.map(|bytes| Loaded(LoadedInner::Bytes(Arc::new(bytes)))))
    }

    /// Runs `f` on the store on the calling thread under the read lock (see
    /// [`read_now`](Self::read_now)). It sees every write the worker has
    /// finished, not the waiting ones: check [`pending`](Self::pending)
    /// first for a cell that may have one.
    pub fn read_with<R>(&self, f: impl FnOnce(&S) -> R) -> R {
        f(&self.shared.read())
    }

    /// Starts loading many cells (in the order given).
    pub fn prefetch(&self, level: &str, cells: impl IntoIterator<Item = Cell>) -> Vec<LoadHandle> {
        cells
            .into_iter()
            .map(|cell| self.load(level, cell))
            .collect()
    }

    /// Waits until every write queued so far is in the store and the store
    /// has synced ([`CellStore::sync`]). Returns the first error of a write
    /// or sync since the last [`take_errors`](Self::take_errors), if any
    /// (the errors stay listed).
    pub fn flush(&self) -> Result<(), String> {
        let mut state = self.lock();
        state.sync_requested += 1;
        let target = state.sync_requested;
        self.shared.work.notify_one();
        while state.synced < target {
            state = self.shared.done.wait(state).expect("store worker");
        }
        match state.errors.first() {
            // Of a sync, which is about no cell.
            Some((level, _, error)) if level.is_empty() => Err(error.to_string()),
            Some((level, cell, error)) => Err(format!("{level} {cell}: {error}")),
            None => Ok(()),
        }
    }

    /// Runs `f` on the store on the worker thread after every write queued
    /// so far, and waits for its result (listings, maintenance). A panic of
    /// `f` comes out here.
    pub fn with_store<R: Send + 'static>(&self, f: impl FnOnce(&mut S) -> R + Send + 'static) -> R {
        let slot = Arc::new((Mutex::new(None), Condvar::new()));
        let result = slot.clone();
        let mut state = self.lock();
        state.jobs.push_back(Box::new(move |store| {
            let value = panic::catch_unwind(AssertUnwindSafe(|| f(store)));
            *result.0.lock().expect("job") = Some(value);
            result.1.notify_all();
        }));
        drop(state);
        self.shared.work.notify_one();
        let mut value = slot.0.lock().expect("job");
        loop {
            match value.take() {
                Some(Ok(value)) => return value,
                Some(Err(panic)) => {
                    drop(value);
                    panic::resume_unwind(panic);
                }
                None => {}
            }
            value = slot.1.wait(value).expect("job");
        }
    }

    /// Every stored cell of a level, in cell order, counting waiting writes
    /// and deletes.
    pub fn cells(&self, level: &str) -> Result<Vec<Cell>, StoreError> {
        let owned = level.to_owned();
        self.with_store(move |store| store.cells(&owned))
    }

    /// Failed writes, deletes and syncs since the last call, oldest first.
    /// A store-wide sync error uses an empty level and `Cell::default()`.
    /// Draining these errors does not retry failed writes or retain their payloads.
    pub fn take_errors(&self) -> Vec<(String, Cell, StoreError)> {
        std::mem::take(&mut self.lock().errors)
    }

    /// Counters.
    pub fn stats(&self) -> WorkerStats {
        let state = self.lock();
        let mut stats = state.stats;
        stats.pending_writes = state.queued_writes + state.in_flight;
        stats.pending_loads = state.loads.len()
            + state
                .queue
                .iter()
                .filter(|op| matches!(op, Op::Load(_)))
                .count();
        stats
    }

    /// Whether nothing is waiting or running.
    pub fn is_idle(&self) -> bool {
        let state = self.lock();
        state.queue.is_empty()
            && state.loads.is_empty()
            && state.jobs.is_empty()
            && state.in_flight == 0
    }
}

impl Write {
    fn loaded(self) -> Option<Loaded> {
        match self {
            Write::Bytes(bytes) => Some(Loaded(LoadedInner::Bytes(bytes))),
            Write::Deferred(deferred) => Some(Loaded(LoadedInner::Pending(deferred))),
            Write::Delete => None,
        }
    }
}

impl<S> State<S> {
    /// The newest write of `key` waiting or being applied.
    fn waiting(&self, key: &Key) -> Option<Write> {
        if let Some((_, write)) = self.writes.get(key) {
            return Some(write.clone());
        }
        match &self.flying {
            Some((flying, write)) if flying == key => Some(write.clone()),
            _ => None,
        }
    }
}

impl<S: CellStore + Send + Sync + 'static> Drop for StoreWorker<S> {
    fn drop(&mut self) {
        let _ = self.flush();
        self.lock().shutdown = true;
        self.shared.work.notify_all();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn read<S: CellStore>(shared: &Shared<S>, load: &LoadHandle) {
    let result = guarded(|| shared.read().read(load.level(), load.cell()))
        .map(|bytes| bytes.map(|bytes| Loaded(LoadedInner::Bytes(Arc::new(bytes)))));
    load.resolve(result);
}

fn run<S: CellStore>(shared: &Shared<S>) {
    let mut state = shared.state.lock().expect("store worker");
    loop {
        if let Some(load) = state.loads.pop_front() {
            drop(state);
            read(shared, &load);
            state = shared.state.lock().expect("store worker");
            state.stats.loads += 1;
            continue;
        }
        if let Some(op) = state.queue.pop_front() {
            let (key, write) = match op {
                Op::Load(load) => {
                    drop(state);
                    read(shared, &load);
                    state = shared.state.lock().expect("store worker");
                    state.stats.loads += 1;
                    continue;
                }
                Op::Write(key, write, seq) => {
                    let newest = state.writes.get(&key).is_some_and(|entry| entry.0 == seq);
                    let write = match write {
                        Some(write) => {
                            if newest {
                                state.writes.remove(&key);
                            }
                            write
                        }
                        None => state.writes.remove(&key).expect("queued write").1,
                    };
                    (key, write)
                }
            };
            state.queued_writes -= 1;
            state.in_flight += 1;
            state.flying = Some((key.clone(), write.clone()));
            drop(state);
            // Encode before taking the lock, so readers don't wait on it.
            let bytes = match &write {
                Write::Bytes(bytes) => Ok(Some(bytes.clone())),
                Write::Deferred(deferred) => deferred.bytes().map(Some),
                Write::Delete => Ok(None),
            };
            let result = bytes.and_then(|bytes| {
                guarded(|| {
                    let mut store = shared.write();
                    match bytes {
                        Some(bytes) => store.write(&key.0, key.1, &bytes),
                        None => store.delete(&key.0, key.1).map(|_| ()),
                    }
                })
            });
            state = shared.state.lock().expect("store worker");
            state.in_flight -= 1;
            state.flying = None;
            state.stats.writes += 1;
            if let Err(error) = result {
                state.errors.push((key.0, key.1, error));
            }
            continue;
        }
        if let Some(job) = state.jobs.pop_front() {
            drop(state);
            job(&mut shared.write());
            state = shared.state.lock().expect("store worker");
            continue;
        }
        if state.synced < state.sync_requested {
            let target = state.sync_requested;
            drop(state);
            let result = guarded(|| shared.write().sync());
            state = shared.state.lock().expect("store worker");
            if let Err(error) = result {
                state.errors.push((String::new(), Cell::default(), error));
            }
            state.synced = target;
            shared.done.notify_all();
            continue;
        }
        if state.shutdown {
            return;
        }
        state = shared.work.wait(state).expect("store worker");
    }
}
