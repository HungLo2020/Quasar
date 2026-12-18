//! Measures quasar-memory against plain std collections.
//!
//! `cargo run --release -p quasar-memory --example memory_benchmark`
//! (`-- --quick` for a fast smoke run). Prints a Markdown table of
//! nanoseconds per operation; docs/memory.md records a run.
use quasar_memory::{Arena, MemoryBudget, Pool, VecPool};
use std::collections::HashMap;
use std::hint::black_box;
use std::time::Instant;

type Payload = [f32; 16];

fn time(label: &str, ops: u64, f: impl FnOnce()) -> f64 {
    let start = Instant::now();
    f();
    let ns = start.elapsed().as_nanos() as f64 / ops as f64;
    println!("| {label} | {ns:.1} |");
    ns
}

fn main() {
    let quick = std::env::args().any(|a| a == "--quick");
    let rounds: u64 = if quick { 20 } else { 400 };
    let live = 10_000usize;
    println!("| case | ns per op |\n|---|---|");

    // Churn: keep `live` objects, replace a tenth each round.
    let churn_ops = rounds * live as u64 / 10;
    let pool = time("Pool insert+remove churn", churn_ops, || {
        let mut pool = Pool::new();
        let mut hs: Vec<_> = (0..live).map(|_| pool.insert([0.0f32; 16])).collect();
        for r in 0..rounds as usize {
            for i in (r % 10..live).step_by(10) {
                pool.remove(hs[i]);
                hs[i] = pool.insert([i as f32; 16]);
            }
        }
        black_box(pool.len());
    });
    let boxes = time("Box<T> drop+allocate churn", churn_ops, || {
        let mut v: Vec<Box<Payload>> = (0..live).map(|_| Box::new([0.0f32; 16])).collect();
        for r in 0..rounds as usize {
            for i in (r % 10..live).step_by(10) {
                // A fresh allocation is the point of this case.
                #[allow(clippy::replace_box)]
                {
                    v[i] = Box::new([i as f32; 16]);
                }
            }
        }
        black_box(v.len());
    });
    let map = time("HashMap<u64, T> remove+insert churn", churn_ops, || {
        let mut m: HashMap<u64, Payload> = (0..live as u64).map(|i| (i, [0.0; 16])).collect();
        let mut next = live as u64;
        let mut keys: Vec<u64> = (0..live as u64).collect();
        for r in 0..rounds as usize {
            for i in (r % 10..live).step_by(10) {
                m.remove(&keys[i]);
                m.insert(next, [i as f32; 16]);
                keys[i] = next;
                next += 1;
            }
        }
        black_box(m.len());
    });

    // Lookup through handles vs map keys.
    let lookups = rounds * live as u64;
    let mut pool_store = Pool::new();
    let handles: Vec<_> = (0..live)
        .map(|i| pool_store.insert([i as f32; 16]))
        .collect();
    let map_store: HashMap<u64, Payload> = (0..live as u64).map(|i| (i, [i as f32; 16])).collect();
    time("Pool get by handle", lookups, || {
        let mut sum = 0.0;
        for _ in 0..rounds {
            for h in &handles {
                sum += pool_store[*h][0];
            }
        }
        black_box(sum);
    });
    time("HashMap get by key", lookups, || {
        let mut sum = 0.0;
        for _ in 0..rounds {
            for k in 0..live as u64 {
                sum += map_store[&k][0];
            }
        }
        black_box(sum);
    });

    // Per-frame scratch lists.
    let frame_items = 2_000usize;
    let frame_ops = rounds * frame_items as u64;
    let arena = time("Arena alloc, reset per frame", frame_ops, || {
        let mut a = Arena::new();
        for _ in 0..rounds {
            for i in 0..frame_items {
                a.alloc([i as f32; 16]);
            }
            black_box(a.len());
            a.reset();
        }
    });
    let fresh = time("new Vec per frame", frame_ops, || {
        for _ in 0..rounds {
            let mut v = Vec::new();
            for i in 0..frame_items {
                v.push([i as f32; 16]);
            }
            black_box(v.len());
        }
    });
    let reused = time("one Vec cleared per frame", frame_ops, || {
        let mut v = Vec::new();
        for _ in 0..rounds {
            v.clear();
            for i in 0..frame_items {
                v.push([i as f32; 16]);
            }
            black_box(v.len());
        }
    });
    let pooled = time("VecPool take per frame", frame_ops, || {
        let p = VecPool::new(4, 1 << 20);
        for _ in 0..rounds {
            let mut v = p.take();
            for i in 0..frame_items {
                v.push([i as f32; 16]);
            }
            black_box(v.len());
        }
    });

    // Large per-frame lists (12.8 MB): past glibc's mmap threshold a fresh
    // Vec maps and unmaps pages every frame.
    let big_items = 200_000usize;
    let big_rounds = rounds / 10;
    let big_ops = big_rounds * big_items as u64;
    let big_fresh = time("new Vec per frame, 200k items", big_ops, || {
        for _ in 0..big_rounds {
            let mut v = Vec::new();
            for i in 0..big_items {
                v.push([i as f32; 16]);
            }
            black_box(v.len());
        }
    });
    let big_arena = time("Arena reset per frame, 200k items", big_ops, || {
        let mut a = Arena::new();
        for _ in 0..big_rounds {
            for i in 0..big_items {
                a.alloc([i as f32; 16]);
            }
            black_box(a.len());
            a.reset();
        }
    });
    let big_pool = time("VecPool take per frame, 200k items", big_ops, || {
        let p = VecPool::new(4, 1 << 20);
        for _ in 0..big_rounds {
            let mut v = p.take();
            for i in 0..big_items {
                v.push([i as f32; 16]);
            }
            black_box(v.len());
        }
    });

    let budget = MemoryBudget::new();
    budget.set_limit("x", u64::MAX / 4);
    let charges = rounds * 1000;
    time("MemoryBudget try_charge+drop", charges, || {
        for _ in 0..charges {
            black_box(budget.try_charge("x", 64).unwrap());
        }
    });
    let handle = budget.category_handle("x");
    time("BudgetCategory try_charge+drop", charges, || {
        for _ in 0..charges {
            black_box(handle.try_charge(64).unwrap());
        }
    });

    println!();
    println!(
        "pool vs box churn: {:.2}x, pool vs map churn: {:.2}x",
        boxes / pool,
        map / pool
    );
    println!(
        "arena vs new vec: {:.2}x, vec pool vs new vec: {:.2}x, cleared vec vs new vec: {:.2}x",
        fresh / arena,
        fresh / pooled,
        fresh / reused
    );
    println!(
        "200k items: arena vs new vec: {:.2}x, vec pool vs new vec: {:.2}x",
        big_fresh / big_arena,
        big_fresh / big_pool
    );
}
