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
//! * Read-your-writes: a load of a cell with a write still waiting is
//!   answered from that write, without touching the store.
//! * [`flush`](StoreWorker::flush) is a barrier for save points and
//!   shutdown: it returns once every write queued before it is in the store
//!   and the store has synced.
//! * Failed writes are kept for the tick to read
//!   ([`take_errors`](StoreWorker::take_errors)); failed loads come back in
//!   their handle.
//!
//! The worker is format-agnostic: a game that must read or write an
//! existing save format implements [`CellStore`] for it and gets the same
//! background IO.

use crate::cell::Cell;
use crate::store::{CellStore, StoreError};
use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};

type Key = (String, Cell);

#[derive(Clone)]
enum Write {
    Bytes(Arc<Vec<u8>>),
    Delete,
}

type LoadResult = Result<Option<Arc<Vec<u8>>>, StoreError>;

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
        self.slot.result.lock().expect("load slot").take()
    }

    /// Waits for the result and takes it.
    pub fn wait(self) -> Result<Option<Arc<Vec<u8>>>, StoreError> {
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

type Job<S> = Box<dyn FnOnce(&mut S) + Send>;

struct State<S> {
    writes: BTreeMap<Key, Write>,
    order: VecDeque<Key>,
    loads: VecDeque<LoadHandle>,
    jobs: VecDeque<Job<S>>,
    /// Writes taken by the worker and not yet finished.
    in_flight: usize,
    sync_requested: u64,
    synced: u64,
    errors: Vec<(String, Cell, StoreError)>,
    stats: WorkerStats,
    shutdown: bool,
}

struct Shared<S> {
    state: Mutex<State<S>>,
    /// Signals the worker.
    work: Condvar,
    /// Signals waiters (flush).
    done: Condvar,
}

/// A [`CellStore`] run on a background thread (see the module docs).
///
/// Dropping it flushes and joins the thread.
pub struct StoreWorker<S: CellStore + Send + 'static> {
    shared: Arc<Shared<S>>,
    thread: Option<JoinHandle<()>>,
}

impl<S: CellStore + Send + 'static> StoreWorker<S> {
    /// Moves `store` to a new thread named `quasar-store`.
    pub fn new(store: S) -> std::io::Result<Self> {
        Self::named(store, "quasar-store")
    }

    /// Like [`new`](Self::new) with a thread name.
    pub fn named(store: S, name: &str) -> std::io::Result<Self> {
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                writes: BTreeMap::new(),
                order: VecDeque::new(),
                loads: VecDeque::new(),
                jobs: VecDeque::new(),
                in_flight: 0,
                sync_requested: 0,
                synced: 0,
                errors: Vec::new(),
                stats: WorkerStats::default(),
                shutdown: false,
            }),
            work: Condvar::new(),
            done: Condvar::new(),
        });
        let worker = shared.clone();
        let thread = thread::Builder::new()
            .name(name.to_owned())
            .spawn(move || run(store, &worker))?;
        Ok(Self {
            shared,
            thread: Some(thread),
        })
    }

    fn lock(&self) -> MutexGuard<'_, State<S>> {
        self.shared.state.lock().expect("store worker")
    }

    fn queue_write(&self, level: &str, cell: Cell, write: Write) {
        let mut state = self.lock();
        let key = (level.to_owned(), cell);
        if state.writes.insert(key.clone(), write).is_some() {
            state.stats.coalesced += 1;
        } else {
            state.order.push_back(key);
        }
        drop(state);
        self.shared.work.notify_one();
    }

    /// Queues a write of `bytes` for `cell` (replacing a write of the same
    /// cell still waiting).
    pub fn save(&self, level: &str, cell: Cell, bytes: impl Into<Arc<Vec<u8>>>) {
        self.queue_write(level, cell, Write::Bytes(bytes.into()));
    }

    /// Queues a delete of `cell` (replacing a write still waiting).
    pub fn delete(&self, level: &str, cell: Cell) {
        self.queue_write(level, cell, Write::Delete);
    }

    /// Starts loading `cell`. A cell with a write still waiting is answered
    /// at once from that write.
    pub fn load(&self, level: &str, cell: Cell) -> LoadHandle {
        let handle = LoadHandle::new(level, cell);
        let mut state = self.lock();
        let key = (level.to_owned(), cell);
        if let Some(write) = state.writes.get(&key).cloned() {
            state.stats.loads_from_pending += 1;
            drop(state);
            handle.resolve(Ok(match write {
                Write::Bytes(bytes) => Some(bytes),
                Write::Delete => None,
            }));
            return handle;
        }
        state.loads.push_back(handle.clone());
        drop(state);
        self.shared.work.notify_one();
        handle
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
            Some((level, cell, error)) => Err(format!("{level} {cell}: {error}")),
            None => Ok(()),
        }
    }

    /// Runs `f` on the store on the worker thread after every write queued
    /// so far, and waits for its result (listings, maintenance).
    pub fn with_store<R: Send + 'static>(&self, f: impl FnOnce(&mut S) -> R + Send + 'static) -> R {
        let slot = Arc::new((Mutex::new(None), Condvar::new()));
        let result = slot.clone();
        let mut state = self.lock();
        state.jobs.push_back(Box::new(move |store| {
            *result.0.lock().expect("job") = Some(f(store));
            result.1.notify_all();
        }));
        drop(state);
        self.shared.work.notify_one();
        let mut value = slot.0.lock().expect("job");
        loop {
            if let Some(value) = value.take() {
                return value;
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

    /// Failed writes since the last call, oldest first.
    pub fn take_errors(&self) -> Vec<(String, Cell, StoreError)> {
        std::mem::take(&mut self.lock().errors)
    }

    /// Counters.
    pub fn stats(&self) -> WorkerStats {
        let state = self.lock();
        let mut stats = state.stats;
        stats.pending_writes = state.writes.len() + state.in_flight;
        stats.pending_loads = state.loads.len();
        stats
    }

    /// Whether nothing is waiting or running.
    pub fn is_idle(&self) -> bool {
        let state = self.lock();
        state.writes.is_empty()
            && state.loads.is_empty()
            && state.jobs.is_empty()
            && state.in_flight == 0
    }
}

impl<S: CellStore + Send + 'static> Drop for StoreWorker<S> {
    fn drop(&mut self) {
        let _ = self.flush();
        self.lock().shutdown = true;
        self.shared.work.notify_all();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn run<S: CellStore>(mut store: S, shared: &Shared<S>) {
    let mut state = shared.state.lock().expect("store worker");
    loop {
        if let Some(load) = state.loads.pop_front() {
            drop(state);
            let result = store
                .read(load.level(), load.cell())
                .map(|bytes| bytes.map(Arc::new));
            load.resolve(result);
            state = shared.state.lock().expect("store worker");
            state.stats.loads += 1;
            continue;
        }
        if let Some(key) = state.order.pop_front() {
            let write = state.writes.remove(&key).expect("queued write");
            state.in_flight += 1;
            drop(state);
            let result = match &write {
                Write::Bytes(bytes) => store.write(&key.0, key.1, bytes),
                Write::Delete => store.delete(&key.0, key.1).map(|_| ()),
            };
            state = shared.state.lock().expect("store worker");
            state.in_flight -= 1;
            state.stats.writes += 1;
            if let Err(error) = result {
                state.errors.push((key.0, key.1, error));
            }
            continue;
        }
        if let Some(job) = state.jobs.pop_front() {
            drop(state);
            job(&mut store);
            state = shared.state.lock().expect("store worker");
            continue;
        }
        if state.synced < state.sync_requested {
            let target = state.sync_requested;
            drop(state);
            let result = store.sync();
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
