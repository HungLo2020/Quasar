//! Saving and loading grids in the background.
use super::{GridCommit, GridError, GridIndex, GridStore, StoredGrid};
use quasar_voxel::{GridId, GridTransform};
use quasar_world::{CellStore, StoreError};
use std::collections::VecDeque;
use std::io;
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};

/// Something the background thread is working on.
pub struct GridJob<T>(Mutex<Receiver<Result<T, GridError>>>);

fn stopped() -> GridError {
    GridError::Store(StoreError::Io(io::Error::other(
        "the thread that saves grids has stopped",
    )))
}

impl<T> GridJob<T> {
    /// The result once it is there. It is given out once; later calls say
    /// `None`, or that the thread is gone.
    pub fn try_take(&self) -> Option<Result<T, GridError>> {
        match self.0.lock().expect("grid job").try_recv() {
            Ok(result) => Some(result),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(Err(stopped())),
        }
    }

    /// Waits for the result.
    pub fn wait(self) -> Result<T, GridError> {
        let receiver = self.0.into_inner().expect("grid job");
        receiver.recv().unwrap_or_else(|_| Err(stopped()))
    }
}

type Work<S> = Box<dyn FnOnce(&mut GridStore<S>) + Send>;

enum Op<S> {
    Commit(GridCommit),
    /// A load of this grid, which only waits for saves of it.
    Load(GridId, Work<S>),
    /// Anything else, which waits for all that came before.
    Run(Work<S>),
    Flush(Sender<Result<(), GridError>>),
}

struct State<S> {
    queue: VecDeque<Op<S>>,
    /// Counting everything that waits.
    index: GridIndex,
    errors: Vec<GridError>,
    is_busy: bool,
    is_closed: bool,
}

struct Shared<S> {
    state: Mutex<State<S>>,
    work: Condvar,
}

impl<S> Shared<S> {
    fn lock(&self) -> MutexGuard<'_, State<S>> {
        self.state.lock().expect("grid saver")
    }
}

/// A [`GridStore`] on a thread of its own, so that no tick waits for the
/// disk.
///
/// Commits that are still waiting are joined into one, so a grid that is
/// saved many times is written once, and what was all or nothing stays so.
/// Loading a grid gives what was last committed, written yet or not. When
/// writing fails, a full disk for example, [`take_errors`](Self::take_errors)
/// says so and the save is tried again with the next one; nothing is
/// forgotten while the game runs.
///
/// Dropping it saves what is waiting first.
pub struct GridSaver<S: CellStore + Send + 'static> {
    shared: Arc<Shared<S>>,
    thread: Option<JoinHandle<()>>,
}

impl<S: CellStore + Send + 'static> GridSaver<S> {
    pub fn new(store: GridStore<S>) -> io::Result<Self> {
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                queue: VecDeque::new(),
                index: store.index().clone(),
                errors: Vec::new(),
                is_busy: false,
                is_closed: false,
            }),
            work: Condvar::new(),
        });
        let worker = shared.clone();
        let thread = thread::Builder::new()
            .name("quasar-grids".into())
            .spawn(move || {
                let guard = Guard(&worker);
                run(&worker, store);
                drop(guard);
            })?;
        Ok(Self {
            shared,
            thread: Some(thread),
        })
    }

    /// Saves everything in `commit` in the background, or nothing of it.
    /// Fails at once if something in it can't be saved.
    pub fn commit(&self, commit: GridCommit) -> Result<(), GridError> {
        if commit.is_empty() {
            return Ok(());
        }
        let mut state = self.shared.lock();
        if state.is_closed {
            return Err(stopped());
        }
        commit.check(&state.index)?;
        commit.foresee(&mut state.index);
        match state.queue.back_mut() {
            Some(Op::Commit(waiting)) => waiting.append(commit),
            _ => state.queue.push_back(Op::Commit(commit)),
        }
        drop(state);
        self.shared.work.notify_one();
        Ok(())
    }

    /// Starts to load a grid. The result is `None` if there is none.
    pub fn load(&self, grid: GridId) -> GridJob<Option<StoredGrid>> {
        self.load_with(grid, |grid| grid)
    }

    /// Like [`load`](Self::load), and makes something of the grid on the
    /// background thread, such as its volume.
    pub fn load_with<T: Send + 'static>(
        &self,
        grid: GridId,
        make: impl FnOnce(StoredGrid) -> T + Send + 'static,
    ) -> GridJob<Option<T>> {
        self.queue(
            move |store| Ok(store.load(grid)?.map(make)),
            |work| Op::Load(grid, work),
        )
    }

    /// Takes a stored grid and what hangs on it to another scene: see
    /// [`GridStore::transfer`]. For grids that are in the game now, commit
    /// their records with the new scene instead.
    pub fn transfer(&self, grid: GridId, scene: &str, to: GridTransform) -> GridJob<Vec<GridId>> {
        let scene = scene.to_owned();
        self.run(move |store| store.transfer(grid, &scene, to))
    }

    /// Does something with the store after all that was asked before.
    pub fn run<T: Send + 'static>(
        &self,
        work: impl FnOnce(&mut GridStore<S>) -> Result<T, GridError> + Send + 'static,
    ) -> GridJob<T> {
        self.queue(work, Op::Run)
    }

    fn queue<T: Send + 'static>(
        &self,
        work: impl FnOnce(&mut GridStore<S>) -> Result<T, GridError> + Send + 'static,
        op: impl FnOnce(Work<S>) -> Op<S>,
    ) -> GridJob<T> {
        let (sender, receiver) = channel();
        let work = op(Box::new(move |store| {
            // Nobody may be waiting any more.
            let _ = sender.send(work(store));
        }));
        let mut state = self.shared.lock();
        if !state.is_closed {
            state.queue.push_back(work);
        }
        drop(state);
        self.shared.work.notify_one();
        GridJob(Mutex::new(receiver))
    }

    /// Waits until everything asked for so far is safe on the disk. Says
    /// what is wrong if it could not be written.
    pub fn flush(&self) -> Result<(), GridError> {
        let (sender, receiver) = channel();
        let mut state = self.shared.lock();
        if state.is_closed {
            return Err(stopped());
        }
        state.queue.push_back(Op::Flush(sender));
        drop(state);
        self.shared.work.notify_one();
        receiver.recv().unwrap_or_else(|_| Err(stopped()))
    }

    /// Looks at the index, which counts commits that are still waiting.
    pub fn index<R>(&self, look: impl FnOnce(&GridIndex) -> R) -> R {
        look(&self.shared.lock().index)
    }

    /// A number for a new grid that no other had.
    pub fn allocate_id(&self) -> GridId {
        self.shared.lock().index.allocate_id()
    }

    /// What went wrong while saving since the last call. It is tried again.
    pub fn take_errors(&self) -> Vec<GridError> {
        std::mem::take(&mut self.shared.lock().errors)
    }

    /// Whether nothing is waiting.
    pub fn is_idle(&self) -> bool {
        let state = self.shared.lock();
        state.queue.is_empty() && !state.is_busy
    }
}

impl<S: CellStore + Send + 'static> Drop for GridSaver<S> {
    fn drop(&mut self) {
        let _ = self.flush();
        // A poisoned lock means that the thread is gone already.
        if let Ok(mut state) = self.shared.state.lock() {
            state.is_closed = true;
        }
        self.shared.work.notify_one();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Lets those who wait know when the thread ends, also by a panic in a
/// game's own function.
struct Guard<'a, S>(&'a Shared<S>);

impl<S> Drop for Guard<'_, S> {
    fn drop(&mut self) {
        if let Ok(mut state) = self.0.state.lock() {
            state.is_closed = true;
            state.queue.clear();
        }
    }
}

impl<S> State<S> {
    /// The next thing to do: a load that nothing has to go before, or what
    /// waits longest.
    fn next(&mut self) -> Option<Op<S>> {
        let mut before: Vec<&GridCommit> = Vec::new();
        let mut first = None;
        for (i, op) in self.queue.iter().enumerate() {
            match op {
                Op::Commit(commit) => before.push(commit),
                Op::Load(grid, _) if before.iter().all(|c| !c.changes(*grid)) => {
                    first = Some(i);
                    break;
                }
                Op::Load(..) => {}
                Op::Run(_) | Op::Flush(_) => break,
            }
        }
        self.queue.remove(first.unwrap_or(0))
    }
}

fn run<S: CellStore>(shared: &Shared<S>, mut store: GridStore<S>) {
    // A save that could not be written, to go before the next.
    let mut held: Option<GridCommit> = None;
    // The store's index may have changed by other means than commits.
    let mut is_changed = false;
    loop {
        let op = {
            let mut state = shared.lock();
            state.is_busy = false;
            loop {
                if let Some(op) = state.next() {
                    state.is_busy = true;
                    break op;
                }
                if state.is_closed {
                    return;
                }
                state = shared.work.wait(state).expect("grid saver");
            }
        };
        let save = |store: &mut GridStore<S>, held: &mut Option<GridCommit>| {
            let result = match held {
                Some(commit) => store.save(commit),
                None => store.finish(),
            };
            // An unfinished one is in the journal: the store sees to it.
            if matches!(result, Ok(()) | Err(GridError::Unfinished(_))) {
                *held = None;
            }
            result
        };
        match op {
            Op::Commit(commit) => {
                held.get_or_insert_default().append(commit);
                if let Err(e) = save(&mut store, &mut held) {
                    shared.lock().errors.push(e);
                }
            }
            Op::Load(grid, work) => {
                if held.as_ref().is_some_and(|c| c.changes(grid)) {
                    // What is on the disk is older than what the game knows.
                    let _ = save(&mut store, &mut held);
                }
                work(&mut store);
            }
            Op::Run(work) => {
                let _ = save(&mut store, &mut held);
                work(&mut store);
                is_changed = true;
            }
            Op::Flush(sender) => {
                let _ = sender.send(save(&mut store, &mut held));
            }
        }
        if is_changed && !store.is_unfinished() {
            is_changed = false;
            let mut state = shared.lock();
            let mut index = store.index().clone();
            index.skip_to(state.index.next());
            if let Some(held) = &held {
                held.foresee(&mut index);
            }
            for op in &state.queue {
                if let Op::Commit(commit) = op {
                    commit.foresee(&mut index);
                }
            }
            state.index = index;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grids::GridRecord;
    use quasar_math::DVec3;
    use quasar_world::{Cell, MemoryStore};
    use std::sync::atomic::{AtomicBool, Ordering};

    /// A disk that can be full.
    struct Disk(MemoryStore, Arc<AtomicBool>);
    impl CellStore for Disk {
        fn read(&self, level: &str, cell: Cell) -> Result<Option<Vec<u8>>, StoreError> {
            self.0.read(level, cell)
        }
        fn write(&mut self, level: &str, cell: Cell, bytes: &[u8]) -> Result<(), StoreError> {
            if self.1.load(Ordering::SeqCst) {
                return Err(io::Error::other("the disk is full").into());
            }
            self.0.write(level, cell, bytes)
        }
        fn delete(&mut self, level: &str, cell: Cell) -> Result<bool, StoreError> {
            self.0.delete(level, cell)
        }
        fn cells(&self, level: &str) -> Result<Vec<Cell>, StoreError> {
            self.0.cells(level)
        }
    }

    fn commit(id: u64, x: f64, bytes: u8) -> GridCommit {
        let at = GridTransform {
            position: DVec3::new(x, 0.0, 0.0),
            ..GridTransform::default()
        };
        let mut commit = GridCommit::new();
        commit.put(GridRecord::new(GridId(id), "land", at));
        commit.chunk_with(GridId(id), Cell::default(), move || vec![bytes]);
        commit
    }

    #[test]
    fn what_was_committed_is_there_at_once_and_after_opening_again() {
        let dir = tempfile::tempdir().unwrap();
        let store = GridStore::open_regions(dir.path()).unwrap();
        let saver = GridSaver::new(store).unwrap();
        let id = saver.allocate_id();
        let mut jobs = Vec::new();
        for i in 0..50u8 {
            saver.commit(commit(id.0, f64::from(i), i)).unwrap();
            saver.commit(commit(100 + u64::from(i), 0.0, i)).unwrap();
            jobs.push(saver.load_with(id, |grid| grid.chunks[0].1[0]));
            let x = saver.index(|index| index.get(id).unwrap().center.x);
            assert_eq!(x, f64::from(i), "the index doesn't wait");
        }
        for (i, job) in jobs.into_iter().enumerate() {
            assert_eq!(job.wait().unwrap(), Some(i as u8));
        }
        assert!(saver.load(GridId(77)).wait().unwrap().is_none());
        let went = saver.transfer(id, "moon", GridTransform::default());
        saver.commit(commit(300, 0.0, 1)).unwrap();
        assert_eq!(went.wait().unwrap(), [id]);
        saver.flush().unwrap();
        assert_eq!(saver.index(|i| i.get(id).unwrap().scene.clone()), "moon");
        assert_eq!(saver.index(GridIndex::len), 52);
        assert!(saver.allocate_id() > GridId(300));
        let mut gone = GridCommit::new();
        gone.remove(GridId(300));
        saver.commit(gone).unwrap();
        drop(saver);
        let mut store = GridStore::open_regions(dir.path()).unwrap();
        assert_eq!(store.index().len(), 51);
        let grid = store.load(id).unwrap().unwrap();
        assert_eq!(
            (grid.record.scene.as_str(), &grid.chunks[0].1),
            ("moon", &vec![49])
        );
    }

    #[test]
    fn a_full_disk_is_reported_and_nothing_is_lost() {
        let dir = tempfile::tempdir().unwrap();
        let full = Arc::new(AtomicBool::new(true));
        let disk = Disk(MemoryStore::new(), full.clone());
        let saver = GridSaver::new(GridStore::open(dir.path(), disk).unwrap()).unwrap();
        saver.commit(commit(1, 0.0, 5)).unwrap();
        assert!(saver.flush().is_err());
        assert_eq!(saver.take_errors().len(), 1);
        assert!(saver.load(GridId(1)).wait().is_err());
        full.store(false, Ordering::SeqCst);
        saver.flush().unwrap();
        let grid = saver.load(GridId(1)).wait().unwrap().unwrap();
        assert_eq!(grid.chunks[0].1, [5]);
    }

    #[test]
    fn a_panic_in_the_games_code_does_not_hang_the_game() {
        let dir = tempfile::tempdir().unwrap();
        let store = GridStore::open_regions(dir.path()).unwrap();
        let saver = GridSaver::new(store).unwrap();
        let job: GridJob<()> = saver.run(|_| panic!("a mistake (expected in this test)"));
        assert!(job.wait().is_err());
        assert!(saver.flush().is_err());
        assert!(saver.commit(commit(1, 0.0, 0)).is_err());
    }
}
