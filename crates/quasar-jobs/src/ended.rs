//! Threads of pools that were dropped.
//!
//! Dropping the handle of a thread detaches it. With glibc that can crash if
//! the thread ends at the same moment (its bug 19951), so they are kept until
//! they have ended, and then joined, which doesn't wait for anything.
use std::{
    mem,
    sync::{Mutex, PoisonError},
    thread::{self, JoinHandle},
};

static LEFT: Mutex<Vec<JoinHandle<()>>> = Mutex::new(Vec::new());

/// Takes threads that will end, and joins all those that have.
pub(crate) fn leave(threads: Vec<JoinHandle<()>>) {
    let ended: Vec<_> = {
        let mut left = LEFT.lock().unwrap_or_else(PoisonError::into_inner);
        left.extend(threads);
        let this = thread::current().id();
        let (ended, rest) = mem::take(&mut *left)
            .into_iter()
            .partition(|thread| thread.is_finished() && thread.thread().id() != this);
        *left = rest;
        ended
    };
    for thread in ended {
        // It panicked, which its jobs have told already.
        let _ = thread.join();
    }
}

#[cfg(test)]
mod tests {
    use super::LEFT;
    use crate::{JobPool, JobPoolConfig};
    use std::{
        sync::{Arc, mpsc},
        thread,
        time::{Duration, Instant},
    };

    const TIMEOUT: Duration = Duration::from_secs(10);

    /// Threads on the list by the name of their pool.
    fn left(name: &str) -> usize {
        let left = LEFT.lock().unwrap();
        let names = left.iter().filter_map(|t| t.thread().name());
        names.filter(|n| n.starts_with(name)).count()
    }

    #[test]
    fn threads_of_dropped_pools_are_joined_without_waiting_for_jobs() {
        let pool = JobPool::new(JobPoolConfig::new(2, 4).name("left-busy")).unwrap();
        let (started, has_started) = mpsc::channel();
        let (go_on, waits) = mpsc::channel::<()>();
        let job = pool
            .spawn(move |_| {
                started.send(()).unwrap();
                waits
                    .recv_timeout(TIMEOUT)
                    .expect("pool drop did not return");
                Ok::<_, std::convert::Infallible>(())
            })
            .unwrap();
        has_started
            .recv_timeout(TIMEOUT)
            .expect("worker did not start");
        drop(pool);
        assert!(left("left-busy") > 0, "its job still runs");
        go_on
            .send(())
            .expect("worker stopped before pool drop returned");
        drop(job);
        let start = Instant::now();
        while left("left-busy") > 0 {
            assert!(start.elapsed() < TIMEOUT, "never joined");
            thread::sleep(Duration::from_millis(1));
            drop(JobPool::manual());
        }
    }

    #[test]
    fn a_pool_may_be_dropped_by_its_own_thread() {
        let pool = Arc::new(JobPool::new(JobPoolConfig::new(1, 4).name("left-own")).unwrap());
        let own = Arc::clone(&pool);
        let (go_on, waits) = mpsc::channel::<()>();
        let job = pool.spawn(move |_| {
            waits
                .recv_timeout(TIMEOUT)
                .expect("last pool reference was not released");
            drop(own);
            Ok::<_, std::convert::Infallible>(())
        });
        drop(pool);
        go_on.send(()).unwrap();
        job.unwrap()
            .wait_timeout(TIMEOUT)
            .expect("dropping the pool on its own worker did not return")
            .unwrap();
        let start = Instant::now();
        while left("left-own") > 0 {
            assert!(start.elapsed() < TIMEOUT, "never joined");
            thread::sleep(Duration::from_millis(1));
            drop(JobPool::manual());
        }
    }
}
