//! Pools past 16 workers: every job runs once, many workers take part, and
//! scoped results stay in spawn order whatever the worker count.
use quasar_jobs::{JobPool, JobPoolConfig};
use std::collections::HashSet;
use std::sync::{Arc, Mutex};

fn checksum(i: u64) -> u64 {
    // A little work so jobs overlap.
    (0..200u64).fold(i, |a, k| {
        a.wrapping_mul(6364136223846793005).wrapping_add(k)
    })
}

#[test]
fn pools_of_32_and_64_workers_run_every_job_once() {
    for workers in [1, 4, 16, 32, 64] {
        let pool = JobPool::new(JobPoolConfig::new(workers, 8192)).unwrap();
        assert_eq!(pool.worker_count(), workers);
        let threads = Arc::new(Mutex::new(HashSet::new()));
        let handles: Vec<_> = (0..4000u64)
            .map(|i| {
                let threads = threads.clone();
                pool.spawn(move |_| {
                    threads.lock().unwrap().insert(std::thread::current().id());
                    Ok::<_, std::convert::Infallible>(checksum(i))
                })
                .unwrap()
            })
            .collect();
        let results: Vec<u64> = handles.iter().map(|h| h.wait().unwrap()).collect();
        assert_eq!(results, (0..4000).map(checksum).collect::<Vec<_>>());
        let m = pool.metrics();
        assert_eq!((m.submitted, m.completed, m.failed), (4000, 4000, 0));
        assert_eq!(m.workers, workers);
        let used = threads.lock().unwrap().len();
        assert!(
            used >= 1 && used <= workers,
            "{workers} workers, {used} threads used"
        );
        if workers >= 16 {
            assert!(used > 1, "{workers} workers ran everything on one thread");
        }
        pool.shutdown().unwrap();
    }
}

#[test]
fn scoped_results_match_across_worker_counts() {
    let reference: Vec<u64> = (0..512).map(checksum).collect();
    for workers in [1, 17, 32, 64] {
        let pool = JobPool::new(JobPoolConfig::new(workers, 8192)).unwrap();
        let mut data: Vec<u64> = (0..512).collect();
        let sums = pool
            .scope(|s| {
                for chunk in data.chunks_mut(8) {
                    s.spawn(move || {
                        for v in chunk.iter_mut() {
                            *v = checksum(*v);
                        }
                        chunk.iter().copied().fold(0u64, u64::wrapping_add)
                    });
                }
            })
            .unwrap();
        assert_eq!(data, reference, "{workers} workers");
        let expected: Vec<u64> = reference
            .chunks(8)
            .map(|c| c.iter().copied().fold(0u64, u64::wrapping_add))
            .collect();
        assert_eq!(sums, expected);
        pool.shutdown().unwrap();
    }
}
