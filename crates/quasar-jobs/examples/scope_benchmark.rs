//! Scoped jobs against owned jobs on the same data: summing a large slice in
//! chunks. Owned jobs must copy (or `Arc`-share) the data; scoped jobs borrow
//! it. Not statistically rigorous.
//!
//! ```sh
//! cargo run --release -p quasar-jobs --example scope_benchmark
//! ```
use quasar_jobs::{JobPool, JobPoolConfig};
use std::convert::Infallible;
use std::hint::black_box;
use std::time::Instant;

const LEN: usize = 8_000_000;
const CHUNK: usize = 50_000;
const ROUNDS: usize = 20;

fn mix(chunk: &[u64]) -> u64 {
    chunk
        .iter()
        .fold(0u64, |a, v| a.wrapping_mul(31).wrapping_add(*v ^ (v >> 7)))
}

fn main() {
    let data: Vec<u64> = (0..LEN as u64).collect();
    let expected: Vec<u64> = data.chunks(CHUNK).map(mix).collect();
    for workers in [1, 2, 4, 8] {
        let pool = JobPool::new(JobPoolConfig::new(workers, 4096)).unwrap();
        let start = Instant::now();
        for _ in 0..ROUNDS {
            let out = pool
                .scope(|s| {
                    for chunk in data.chunks(CHUNK) {
                        s.spawn(move || mix(chunk));
                    }
                })
                .unwrap();
            assert_eq!(out, expected);
        }
        let scoped = start.elapsed().as_secs_f64() * 1e3 / ROUNDS as f64;

        let start = Instant::now();
        for _ in 0..ROUNDS {
            let handles: Vec<_> = data
                .chunks(CHUNK)
                .map(|chunk| {
                    let owned = chunk.to_vec();
                    pool.spawn(move |_| Ok::<_, Infallible>(mix(&owned)))
                        .unwrap()
                })
                .collect();
            let out: Vec<u64> = handles.iter().map(|h| h.wait().unwrap()).collect();
            assert_eq!(out, expected);
        }
        let owned = start.elapsed().as_secs_f64() * 1e3 / ROUNDS as f64;
        pool.shutdown().unwrap();
        println!(
            "workers={workers}  scoped={scoped:>7.2} ms  owned+copy={owned:>7.2} ms  ({:.2}x)",
            owned / scoped
        );
    }
    let start = Instant::now();
    for _ in 0..ROUNDS {
        black_box(data.chunks(CHUNK).map(mix).collect::<Vec<_>>());
    }
    println!(
        "sequential        {:>7.2} ms",
        start.elapsed().as_secs_f64() * 1e3 / ROUNDS as f64
    );
}
