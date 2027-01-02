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
//! * A write that fails is not lost: the worker keeps the newest one of each
//!   cell, answers loads with it, and tries it again at the next
//!   [`flush`](StoreWorker::flush) or
//!   [`retry_failed`](StoreWorker::retry_failed). The tick reads what went
//!   wrong with [`take_errors`](StoreWorker::take_errors); failed loads come
//!   back in their handle. A panic in the store or in a closure that builds
//!   bytes is such a failure too, and the worker goes on.
//!
//! The worker is format-agnostic: a game that must read or write an
//! existing save format implements [`CellStore`] for it and gets the same
//! background IO.

use crate::cell::Cell;
use crate::store::{CellStore, StoreError};
use std::any::Any;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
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

impl Write {
    /// Whether it may work another time after `error`. Not without bytes, or
    /// for a level that no store can have.
    fn can_retry(&self, error: &StoreError) -> bool {
        let no_bytes = matches!(self, Self::Deferred(d) if matches!(d.bytes.get(), Some(Err(_))));
        !no_bytes && !matches!(error, StoreError::BadLevelName(_))
    }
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
    /// Loads go before queued writes (default `true`), but for one write after
    /// every few loads, so that a world that is always loading is also saved.
    /// With `false` a load waits behind the writes queued before it, so the
    /// store sees reads and writes in submission order.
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

/// Loads in a row, at most, while something else waits.
const LOADS_IN_A_ROW: u32 = 8;

enum Op<S> {
    /// A write; `Some` carries it (non-coalescing), `None` takes the newest
    /// from the map (coalescing). The number matches the map entry it
    /// belongs to.
    Write(Key, Option<Write>, u64),
    Load(LoadHandle),
    Job(Job<S>),
    /// A sync for all flushes up to this one. With `last` it isn't put off any
    /// more until those that wait behind it.
    Sync {
        upto: u64,
        last: bool,
    },
}

struct State<S> {
    options: WorkerOptions,
    /// The newest waiting write of each cell, with its sequence number.
    writes: BTreeMap<Key, (u64, Write)>,
    queue: VecDeque<Op<S>>,
    queued_writes: usize,
    next_seq: u64,
    loads: VecDeque<LoadHandle>,
    /// Those done since the last thing in the queue.
    loads_in_a_row: u32,
    queued_jobs: usize,
    /// Writes taken by the worker and not yet finished.
    in_flight: usize,
    /// The write the worker is applying now, readable until it is done.
    flying: Option<(Key, Write)>,
    /// The newest write of each cell, if it failed.
    failed: BTreeMap<Key, Write>,
    sync_requested: u64,
    synced: u64,
    /// The flushes that wait, by the sync they asked for, and what went wrong
    /// since. Theirs alone, whoever takes the `errors`.
    flushes: BTreeMap<u64, Option<String>>,
    errors: Vec<(String, Cell, StoreError)>,
    /// The cells those are about.
    told: BTreeSet<Key>,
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
                loads_in_a_row: 0,
                queued_jobs: 0,
                in_flight: 0,
                flying: None,
                failed: BTreeMap::new(),
                sync_requested: 0,
                synced: 0,
                flushes: BTreeMap::new(),
                errors: Vec::new(),
                told: BTreeSet::new(),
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
        state.queue_write((level.to_owned(), cell), write);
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

    /// The newest write of `cell` still waiting, being written or failed,
    /// without queuing a load: `Some(Some(_))` is such a write, `Some(None)`
    /// such a delete, `None` nothing waiting (the store has every write of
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
    /// has synced ([`CellStore::sync`]). Writes that failed before are tried
    /// again first. Returns the first error of a write or sync since the last
    /// [`take_errors`](Self::take_errors), if any (the errors stay listed),
    /// so after reading those, `Ok` means that everything is saved. That also
    /// holds while other threads flush or take the errors.
    ///
    /// It doesn't wait for what other threads go on to load and save meanwhile.
    pub fn flush(&self) -> Result<(), String> {
        let sync = self.start_flush();
        self.end_flush(sync)
    }

    /// Asks for a sync after everything queued so far.
    fn start_flush(&self) -> u64 {
        let mut state = self.lock();
        state.retry_failed();
        state.sync_requested += 1;
        let sync = state.sync_requested;
        let before = state.errors.first().map(|(l, c, e)| told(l, *c, e));
        state.flushes.insert(sync, before);
        match state.queue.back_mut() {
            Some(Op::Sync { upto, .. }) => *upto = sync,
            _ => {
                let last = false;
                state.queue.push_back(Op::Sync { upto: sync, last });
            }
        }
        drop(state);
        self.shared.work.notify_one();
        sync
    }

    fn end_flush(&self, sync: u64) -> Result<(), String> {
        let mut state = self.lock();
        while state.synced < sync {
            state = self.shared.done.wait(state).expect("store worker");
        }
        match state.flushes.remove(&sync).flatten() {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }

    /// The cells whose newest write or delete failed and is kept, in order.
    /// A newer write of a cell takes the place of the failed one.
    pub fn failed_writes(&self) -> Vec<(String, Cell)> {
        self.lock().failed.keys().cloned().collect()
    }

    /// Queues the [`failed_writes`](Self::failed_writes) again, without
    /// waiting for them. [`flush`](Self::flush) does it too.
    pub fn retry_failed(&self) {
        self.lock().retry_failed();
        self.shared.work.notify_one();
    }

    /// Gives the [`failed_writes`](Self::failed_writes) up: the store keeps
    /// what it has of those cells.
    pub fn forget_failed(&self) {
        self.lock().failed.clear();
    }

    /// Runs `f` on the store on the worker thread after every write queued
    /// so far, and waits for its result (listings, maintenance). A panic of
    /// `f` comes out here.
    pub fn with_store<R: Send + 'static>(&self, f: impl FnOnce(&mut S) -> R + Send + 'static) -> R {
        let slot = Arc::new((Mutex::new(None), Condvar::new()));
        let result = slot.clone();
        let mut state = self.lock();
        state.queued_jobs += 1;
        state.queue.push_back(Op::Job(Box::new(move |store| {
            let value = panic::catch_unwind(AssertUnwindSafe(|| f(store)));
            *result.0.lock().expect("job") = Some(value);
            result.1.notify_all();
        })));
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

    /// Every stored cell of a level, in cell order, counting waiting and
    /// failed writes and deletes.
    pub fn cells(&self, level: &str) -> Result<Vec<Cell>, StoreError> {
        let owned = level.to_owned();
        let mut cells = self.with_store(move |store| store.cells(&owned))?;
        for ((_, cell), write) in (self.lock().failed.iter()).filter(|((l, _), _)| l == level) {
            match (cells.binary_search(cell), write) {
                (Ok(at), Write::Delete) => {
                    cells.remove(at);
                }
                (Err(at), Write::Bytes(_) | Write::Deferred(_)) => cells.insert(at, *cell),
                _ => {}
            }
        }
        Ok(cells)
    }

    /// Failed writes, deletes and syncs since the last call, oldest first,
    /// and no more than one for each cell.
    /// A sync error is about the whole store: its level is empty. Reading
    /// the errors changes nothing about the
    /// [`failed_writes`](Self::failed_writes).
    pub fn take_errors(&self) -> Vec<(String, Cell, StoreError)> {
        let mut state = self.lock();
        state.told.clear();
        std::mem::take(&mut state.errors)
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
        state.queue.is_empty() && state.loads.is_empty() && state.in_flight == 0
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

/// An error as text. One of a sync is about no cell.
fn told(level: &str, cell: Cell, error: &StoreError) -> String {
    if level.is_empty() {
        error.to_string()
    } else {
        format!("{level} {cell}: {error}")
    }
}

impl<S> State<S> {
    /// Whether the next load is due before what is in the queue.
    fn loads_now(&self) -> bool {
        // Someone stands still until a flush or a job is done.
        let is_waited_for = self.synced < self.sync_requested || self.queued_jobs > 0;
        let most = if is_waited_for { 1 } else { LOADS_IN_A_ROW };
        self.queue.is_empty() || self.loads_in_a_row < most
    }

    /// Whether a sync can wait for a later one that is in the queue already, so
    /// that many flushes at once share it.
    fn puts_off_sync(&mut self) -> bool {
        let is_sync = |op: &Op<S>| matches!(op, Op::Sync { .. });
        if (self.queue.iter()).any(|op| matches!(op, Op::Sync { last: true, .. })) {
            return true;
        }
        let Some(at) = self.queue.iter().rposition(is_sync) else {
            return false;
        };
        if let Op::Sync { last, .. } = &mut self.queue[at] {
            *last = true;
        }
        true
    }

    /// Tells the flushes that wait for a sync, up to this one.
    fn tell_flushes(&mut self, upto: u64, level: &str, cell: Cell, error: &StoreError) {
        for (_, first) in self.flushes.range_mut(self.synced + 1..=upto) {
            first.get_or_insert_with(|| told(level, cell, error));
        }
    }

    /// The newest write of `key` is this one.
    fn queue_write(&mut self, key: Key, write: Write) {
        self.failed.remove(&key);
        let seq = self.next_seq;
        self.next_seq += 1;
        if self.options.coalesce {
            if let Some(entry) = self.writes.get_mut(&key) {
                // Keeps the first write's place in the queue.
                entry.1 = write;
                self.stats.coalesced += 1;
            } else {
                self.writes.insert(key.clone(), (seq, write));
                self.queue.push_back(Op::Write(key, None, seq));
                self.queued_writes += 1;
            }
        } else {
            self.writes.insert(key.clone(), (seq, write.clone()));
            self.queue.push_back(Op::Write(key, Some(write), seq));
            self.queued_writes += 1;
        }
    }

    fn retry_failed(&mut self) {
        for (key, write) in std::mem::take(&mut self.failed) {
            self.queue_write(key, write);
        }
    }

    /// The newest write of `key` waiting, being applied or failed.
    fn waiting(&self, key: &Key) -> Option<Write> {
        if let Some((_, write)) = self.writes.get(key) {
            return Some(write.clone());
        }
        match &self.flying {
            Some((flying, write)) if flying == key => Some(write.clone()),
            _ => self.failed.get(key).cloned(),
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
        if state.loads_now()
            && let Some(load) = state.loads.pop_front()
        {
            state.loads_in_a_row += 1;
            drop(state);
            read(shared, &load);
            state = shared.state.lock().expect("store worker");
            state.stats.loads += 1;
            continue;
        }
        if let Some(op) = state.queue.pop_front() {
            state.loads_in_a_row = 0;
            let (key, write) = match op {
                Op::Load(load) => {
                    drop(state);
                    read(shared, &load);
                    state = shared.state.lock().expect("store worker");
                    state.stats.loads += 1;
                    continue;
                }
                Op::Job(job) => {
                    state.queued_jobs -= 1;
                    drop(state);
                    job(&mut shared.write());
                    state = shared.state.lock().expect("store worker");
                    continue;
                }
                Op::Sync { upto, last } => {
                    if !last && state.puts_off_sync() {
                        continue;
                    }
                    drop(state);
                    let result = guarded(|| shared.write().sync());
                    state = shared.state.lock().expect("store worker");
                    if let Err(error) = result {
                        state.tell_flushes(upto, "", Cell::default(), &error);
                        state.errors.push((String::new(), Cell::default(), error));
                    }
                    state.synced = upto;
                    shared.done.notify_all();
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
                if write.can_retry(&error) && !state.writes.contains_key(&key) {
                    state.failed.insert(key.clone(), write);
                }
                state.tell_flushes(u64::MAX, &key.0, key.1, &error);
                if state.told.insert(key.clone()) {
                    state.errors.push((key.0, key.1, error));
                }
            }
            continue;
        }
        if state.shutdown {
            return;
        }
        state = shared.work.wait(state).expect("store worker");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::MemoryStore;
    use std::sync::mpsc::{self, Receiver, Sender};

    /// Each sync says that it began, and waits to be told how it ends.
    struct Gate {
        inner: MemoryStore,
        full: bool,
        began: Sender<()>,
        ends: Mutex<Receiver<bool>>,
    }

    impl CellStore for Gate {
        fn read(&self, level: &str, cell: Cell) -> Result<Option<Vec<u8>>, StoreError> {
            self.inner.read(level, cell)
        }
        fn write(&mut self, level: &str, cell: Cell, bytes: &[u8]) -> Result<(), StoreError> {
            match self.full {
                true => Err(other("full".into())),
                false => self.inner.write(level, cell, bytes),
            }
        }
        fn delete(&mut self, level: &str, cell: Cell) -> Result<bool, StoreError> {
            self.inner.delete(level, cell)
        }
        fn cells(&self, level: &str) -> Result<Vec<Cell>, StoreError> {
            self.inner.cells(level)
        }
        fn sync(&mut self) -> Result<(), StoreError> {
            self.began.send(()).unwrap();
            match self.ends.lock().unwrap().recv() {
                Ok(false) => Err(other("unplugged".into())),
                _ => Ok(()),
            }
        }
    }

    fn gate(full: bool) -> (StoreWorker<Gate>, Receiver<()>, Sender<bool>) {
        let (began, has_begun) = mpsc::channel();
        let (end, ends) = mpsc::channel();
        let store = Gate {
            inner: MemoryStore::default(),
            full,
            began,
            ends: Mutex::new(ends),
        };
        (StoreWorker::new(store).unwrap(), has_begun, end)
    }

    /// Waits for an error and takes it, as another thread may at any time.
    fn take(worker: &StoreWorker<Gate>) -> String {
        loop {
            if let [(level, cell, error)] = &worker.take_errors()[..] {
                return told(level, *cell, error);
            }
            thread::yield_now();
        }
    }

    #[test]
    fn a_flush_knows_how_its_own_sync_went() {
        let (worker, began, end) = gate(false);
        let first = worker.start_flush();
        began.recv().unwrap();
        // These come too late for that sync, and share the next one.
        let later = [worker.start_flush(), worker.start_flush()];
        end.send(false).unwrap();
        assert_eq!(take(&worker), "unplugged");
        began.recv().unwrap();
        let last = worker.start_flush();
        end.send(true).unwrap();
        began.recv().unwrap();
        end.send(false).unwrap();
        assert_eq!(take(&worker), "unplugged");
        // In any order, and long after.
        assert_eq!(worker.end_flush(last), Err("unplugged".into()));
        assert_eq!(later.map(|sync| worker.end_flush(sync)), [Ok(()), Ok(())]);
        assert_eq!(worker.end_flush(first), Err("unplugged".into()));
        // It works again.
        end.send(true).unwrap();
        worker.flush().unwrap();
        assert!(worker.lock().flushes.is_empty());
        drop(end);
    }

    #[test]
    fn a_flush_knows_about_failed_writes_that_others_heard_of() {
        let (worker, began, end) = gate(true);
        worker.save("l", Cell::default(), vec![1]);
        let all = [worker.start_flush(), worker.start_flush()];
        assert!(take(&worker).contains("full"));
        began.recv().unwrap();
        // The two share a sync, or have one each.
        end.send(true).unwrap();
        end.send(true).unwrap();
        for sync in all {
            assert!(worker.end_flush(sync).unwrap_err().contains("full"));
        }
        // The second may have tried it again, and told of it again.
        worker.take_errors();
        worker.forget_failed();
        // One that is not kept, because it can never work.
        worker.save_with("l", Cell::column(1, 1), || panic!("no bytes"));
        let bad = worker.start_flush();
        end.send(true).unwrap();
        assert!(worker.end_flush(bad).unwrap_err().contains("no bytes"));
        worker.take_errors();
        worker.forget_failed();
        end.send(true).unwrap();
        worker.flush().unwrap();
        drop(end);
    }

    /// Says what it does next, and waits until it may.
    struct Steps(Mutex<(Sender<String>, Receiver<bool>)>);

    impl Steps {
        fn step(&self, what: String) -> Result<(), StoreError> {
            let both = self.0.lock().unwrap();
            let _ = both.0.send(what);
            match both.1.recv() {
                Ok(false) => Err(other("unplugged".into())),
                _ => Ok(()),
            }
        }
    }

    impl CellStore for Steps {
        fn read(&self, _: &str, cell: Cell) -> Result<Option<Vec<u8>>, StoreError> {
            self.step(format!("read {}", cell.x)).map(|()| None)
        }
        fn write(&mut self, _: &str, cell: Cell, _: &[u8]) -> Result<(), StoreError> {
            self.step(format!("write {}", cell.x))
        }
        fn delete(&mut self, _: &str, _: Cell) -> Result<bool, StoreError> {
            Ok(false)
        }
        fn cells(&self, _: &str) -> Result<Vec<Cell>, StoreError> {
            Ok(Vec::new())
        }
        fn sync(&mut self) -> Result<(), StoreError> {
            self.step("sync".into())
        }
    }

    fn steps() -> (StoreWorker<Steps>, Receiver<String>, Sender<bool>) {
        let (says, said) = mpsc::channel();
        let (go, may) = mpsc::channel();
        let store = Steps(Mutex::new((says, may)));
        (StoreWorker::new(store).unwrap(), said, go)
    }

    #[test]
    fn a_flush_ends_while_others_go_on_loading_and_saving() {
        let (worker, said, go) = steps();
        let mut next = 0;
        // More with every step than one step can do.
        let mut more = |worker: &StoreWorker<Steps>| {
            for _ in 0..2 {
                worker.load("l", Cell::column(-next, 0));
                worker.save("l", Cell::column(next, 0), vec![1]);
                next += 1;
            }
            let mut state = worker.lock();
            state.queued_jobs += 1;
            state.queue.push_back(Op::Job(Box::new(|_| {})));
        };
        more(&worker);
        assert!(said.recv().unwrap().starts_with("read"));
        let first = worker.start_flush();
        let mut done = Vec::new();
        loop {
            more(&worker);
            // The first write fails, and another thread flushes meanwhile.
            go.send(done.len() != 1).unwrap();
            done.push(said.recv().unwrap());
            if done.len() == 2 {
                worker.start_flush();
            }
            if done.last().unwrap() == "sync" {
                break;
            }
        }
        // All that was asked for before the later flush, each after a load.
        assert_eq!(done[..3], ["write 0", "read -1", "write 1"]);
        assert!(done.len() < 30, "{done:?}");
        drop(go);
        assert!(worker.end_flush(first).unwrap_err().contains("unplugged"));
    }

    #[test]
    fn a_world_that_is_always_loading_is_also_saved() {
        let (worker, said, go) = steps();
        let load = |x| worker.load("l", Cell::column(x, 1));
        load(0);
        said.recv().unwrap();
        for x in 1..40 {
            load(x);
        }
        for x in 0..3 {
            worker.save("l", Cell::column(x, 0), vec![1]);
        }
        let done: Vec<String> = (0..30)
            .map(|_| {
                go.send(true).unwrap();
                said.recv().unwrap()
            })
            .collect();
        let writes = done.iter().enumerate().filter(|(_, d)| d.starts_with("w"));
        let writes: Vec<usize> = writes.map(|(i, _)| i).collect();
        assert_eq!(writes, [7, 16, 25]);
        drop(go);
    }

    #[test]
    fn many_flushes_at_once_share_a_sync() {
        let (worker, said, go) = steps();
        worker.save("l", Cell::column(0, 0), vec![1]);
        said.recv().unwrap();
        let all: Vec<u64> = (1..20)
            .map(|x| {
                worker.save("l", Cell::column(x, 0), vec![1]);
                worker.start_flush()
            })
            .collect();
        for _ in 0..21 {
            go.send(true).unwrap();
        }
        for sync in all {
            worker.end_flush(sync).unwrap();
        }
        let said: Vec<String> = said.try_iter().collect();
        assert_eq!(said.iter().filter(|s| *s == "sync").count(), 1);
        drop(go);
    }
}
