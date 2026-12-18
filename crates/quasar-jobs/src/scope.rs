//! Scoped jobs: tasks that borrow from the caller's stack.
//!
//! [`JobPool::scope`] runs every task spawned inside it to completion before
//! it returns, so tasks may borrow anything that outlives the call, like
//! `std::thread::scope`. Results come back in spawn order no matter which
//! worker finished first, so merging them is deterministic.
//!
//! The waiting thread helps: while results are outstanding it runs ready
//! jobs from the same pool itself. That makes nested scopes inside jobs
//! safe (a worker waiting on its children executes them instead of
//! blocking), and lets manual pools run scopes on the calling thread. When
//! the pool is full or shut down, a task runs inline on the spawning thread.

use crate::{JobError, JobPool};
use std::cell::{RefCell, UnsafeCell};
use std::convert::Infallible;
use std::marker::PhantomData;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// One task's result cell. Boxed so its address is stable while more tasks
/// are spawned.
struct Slot<T>(UnsafeCell<Option<T>>);

// SAFETY: a slot is written by exactly one task and read by the scope owner
// only after that task finished (its handle reported completion).
unsafe impl<T: Send> Sync for Slot<T> {}

/// A raw pointer that may cross threads; see `Slot`.
struct SendPtr<T>(*const Slot<T>);
// SAFETY: see `Slot`; the pointee outlives every task of the scope.
unsafe impl<T: Send> Send for SendPtr<T> {}

enum Pending {
    Job(crate::JobHandle<()>),
    /// Ran inline; `Err` if it panicked.
    Inline(Result<(), JobError>),
}

/// A finished task: its result cell and whether it completed.
type Joined<T> = (Box<Slot<T>>, Result<(), JobError>);

/// Spawns tasks that may borrow from the enclosing stack frame. See
/// [`JobPool::scope`].
pub struct Scope<'scope, 'env: 'scope, T> {
    pool: &'scope JobPool,
    tasks: RefCell<Vec<(Box<Slot<T>>, Pending)>>,
    // Invariant in 'scope and 'env, like std's scoped threads.
    _scope: PhantomData<&'scope mut &'scope ()>,
    _env: PhantomData<&'env mut &'env ()>,
}

impl<'scope, 'env, T: Send + 'scope> Scope<'scope, 'env, T> {
    /// Spawns `task` on the pool. Its result is returned by
    /// [`JobPool::scope`] at this spawn's position.
    pub fn spawn<F>(&'scope self, task: F)
    where
        F: FnOnce() -> T + Send + 'scope,
    {
        let slot = Box::new(Slot(UnsafeCell::new(None)));
        let ptr = SendPtr(&*slot as *const Slot<T>);
        let run = move || {
            let ptr = ptr;
            let value = task();
            // SAFETY: this task is the only writer of its slot, and the
            // scope keeps the slot alive until the task has finished.
            unsafe { *(*ptr.0).0.get() = Some(value) };
            Ok::<(), Infallible>(())
        };
        type Task = Box<dyn FnOnce() -> Result<(), Infallible> + Send + 'static>;
        let boxed: Box<dyn FnOnce() -> Result<(), Infallible> + Send + 'scope> = Box::new(run);
        // SAFETY: `JobPool::scope` waits for every spawned job before the
        // borrows captured by `task` ('scope) can end, including when the
        // scope body or a task panics.
        let boxed: Task = unsafe { std::mem::transmute(boxed) };
        // Shared so the task can still run here if the pool refuses it.
        let cell = Arc::new(Mutex::new(Some(boxed)));
        let queued = Arc::clone(&cell);
        let pending = match self
            .pool
            .spawn(move |_| match queued.lock().unwrap().take() {
                Some(task) => task(),
                None => Ok(()),
            }) {
            Ok(handle) => Pending::Job(handle),
            // Full, shut down, or a worker of a full pool: run it here.
            Err(_) => {
                let task = cell.lock().unwrap().take();
                Pending::Inline(match task {
                    Some(task) => catch_unwind(AssertUnwindSafe(task))
                        .map(|_| ())
                        .map_err(JobError::panic),
                    None => Ok(()),
                })
            }
        };
        self.tasks.borrow_mut().push((slot, pending));
    }

    /// Runs `task` on this thread now (never on a worker), keeping its result
    /// in spawn order. Useful for the last chunk of a split.
    pub fn spawn_here<F>(&'scope self, task: F)
    where
        F: FnOnce() -> T + 'scope,
    {
        let slot = Box::new(Slot(UnsafeCell::new(None)));
        let result = catch_unwind(AssertUnwindSafe(task))
            .map(|value| {
                // SAFETY: nobody else can see this slot yet.
                unsafe { *slot.0.get() = Some(value) };
            })
            .map_err(JobError::panic);
        self.tasks
            .borrow_mut()
            .push((slot, Pending::Inline(result)));
    }

    /// Waits for every task, helping the pool while waiting.
    fn join(&self) -> Vec<Joined<T>> {
        let tasks = std::mem::take(&mut *self.tasks.borrow_mut());
        let worker = self.pool.inner.is_worker_thread();
        tasks
            .into_iter()
            .map(|(slot, pending)| {
                let result = match pending {
                    Pending::Inline(result) => result,
                    Pending::Job(handle) => loop {
                        if let Some(result) = handle.try_take() {
                            break result;
                        }
                        if self.pool.run_next().is_some() {
                            continue;
                        }
                        if worker || self.pool.is_manual() {
                            std::thread::yield_now();
                        } else if let Some(result) = handle.wait_timeout(Duration::from_micros(200))
                        {
                            break result;
                        }
                    },
                };
                (slot, result)
            })
            .collect()
    }
}

impl JobPool {
    /// Runs `body`, which spawns tasks borrowing from the caller, and waits
    /// for all of them. Returns their results in spawn order, or the first
    /// failure in spawn order (a panic, or a task that could not be
    /// queued). A panic in `body` is resumed after every task finished.
    ///
    /// ```
    /// use quasar_jobs::{JobPool, JobPoolConfig};
    ///
    /// let pool = JobPool::new(JobPoolConfig::new(4, 1024)).unwrap();
    /// let data: Vec<u64> = (0..1000).collect();
    /// let sums = pool
    ///     .scope(|s| {
    ///         for chunk in data.chunks(100) {
    ///             s.spawn(move || chunk.iter().sum::<u64>());
    ///         }
    ///     })
    ///     .unwrap();
    /// assert_eq!(sums.len(), 10);
    /// assert_eq!(sums.iter().sum::<u64>(), 499_500);
    /// ```
    pub fn scope<'env, T, F>(&self, body: F) -> Result<Vec<T>, JobError>
    where
        T: Send + 'env,
        F: for<'scope> FnOnce(&'scope Scope<'scope, 'env, T>),
    {
        let scope = Scope {
            pool: self,
            tasks: RefCell::new(Vec::new()),
            _scope: PhantomData,
            _env: PhantomData,
        };
        let body_result = catch_unwind(AssertUnwindSafe(|| body(&scope)));
        let joined = scope.join();
        if let Err(payload) = body_result {
            resume_unwind(payload);
        }
        let mut out = Vec::with_capacity(joined.len());
        let mut first_error = None;
        for (slot, result) in joined {
            match result {
                Ok(()) => {
                    if let Some(value) = slot.0.into_inner() {
                        out.push(value);
                    }
                }
                Err(error) => {
                    first_error.get_or_insert(error);
                }
            }
        }
        match first_error {
            Some(error) => Err(error),
            None => Ok(out),
        }
    }
}
