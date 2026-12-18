use quasar_jobs::{JobErrorKind, JobPool, JobPoolConfig};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

fn pool(workers: usize) -> JobPool {
    JobPool::new(JobPoolConfig::new(workers, 4096)).unwrap()
}

#[test]
fn tasks_borrow_mutably_from_the_stack() {
    let pool = pool(4);
    let mut data: Vec<u32> = (0..10_000).collect();
    let lens = pool
        .scope(|s| {
            for chunk in data.chunks_mut(1000) {
                s.spawn(move || {
                    for v in chunk.iter_mut() {
                        *v *= 2;
                    }
                    chunk.len()
                });
            }
        })
        .unwrap();
    assert_eq!(lens, vec![1000; 10]);
    assert!(data.iter().enumerate().all(|(i, v)| *v == i as u32 * 2));
    pool.shutdown().unwrap();
}

#[test]
fn results_merge_in_spawn_order_whatever_finishes_first() {
    let pool = pool(4);
    for _ in 0..5 {
        let out = pool
            .scope(|s| {
                for i in 0..16u64 {
                    s.spawn(move || {
                        // Early tasks take longest.
                        std::thread::sleep(Duration::from_micros((16 - i) * 300));
                        i
                    });
                }
            })
            .unwrap();
        assert_eq!(out, (0..16).collect::<Vec<_>>());
    }
}

#[test]
fn a_panicking_task_fails_the_scope_after_all_tasks_finish() {
    let pool = pool(2);
    let finished = AtomicUsize::new(0);
    let result = pool.scope(|s| {
        for i in 0..8 {
            let finished = &finished;
            s.spawn(move || {
                if i == 3 {
                    panic!("task {i} failed");
                }
                std::thread::sleep(Duration::from_millis(2));
                finished.fetch_add(1, Ordering::SeqCst);
                i
            });
        }
    });
    let error = result.unwrap_err();
    assert_eq!(error.kind(), JobErrorKind::Panicked);
    assert!(error.message().contains("task 3 failed"), "{error}");
    assert_eq!(finished.load(Ordering::SeqCst), 7);
}

#[test]
fn a_panicking_body_waits_for_its_tasks_then_resumes() {
    let pool = pool(2);
    let finished = AtomicUsize::new(0);
    let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        pool.scope(|s| {
            for _ in 0..4 {
                s.spawn(|| {
                    std::thread::sleep(Duration::from_millis(5));
                    finished.fetch_add(1, Ordering::SeqCst);
                });
            }
            panic!("body failed");
        })
    }));
    assert!(caught.is_err());
    assert_eq!(
        finished.load(Ordering::SeqCst),
        4,
        "tasks finished before unwinding"
    );
}

#[test]
fn nested_scopes_inside_jobs_do_not_deadlock() {
    // One worker: the outer task waits on inner tasks that only it can run.
    let pool = pool(1);
    let data: Vec<u64> = (1..=100).collect();
    let pool_ref = &pool;
    let sums = pool
        .scope(|s| {
            for chunk in data.chunks(25) {
                s.spawn(move || {
                    pool_ref
                        .scope(|inner| {
                            for part in chunk.chunks(5) {
                                inner.spawn(move || part.iter().sum::<u64>());
                            }
                        })
                        .unwrap()
                        .iter()
                        .sum::<u64>()
                });
            }
        })
        .unwrap();
    assert_eq!(sums.iter().sum::<u64>(), 5050);
}

#[test]
fn manual_pools_run_scopes_on_the_caller() {
    let pool = JobPool::manual();
    let words = ["a", "bb", "ccc"];
    let lens = pool
        .scope(|s| {
            for w in &words {
                s.spawn(move || w.len());
            }
            s.spawn_here(|| 0);
        })
        .unwrap();
    assert_eq!(lens, [1, 2, 3, 0]);
}

#[test]
fn a_full_pool_runs_tasks_inline() {
    let pool = JobPool::new(JobPoolConfig::new(1, 2)).unwrap();
    let out = pool
        .scope(|s| {
            for i in 0..50 {
                s.spawn(move || {
                    std::thread::sleep(Duration::from_micros(100));
                    i
                });
            }
        })
        .unwrap();
    assert_eq!(out, (0..50).collect::<Vec<_>>());
}
