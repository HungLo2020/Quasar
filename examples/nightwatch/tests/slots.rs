//! Engine gate 2 (shooter half): a 1,024-slot entity pool runs in slot
//! order under G_Spawn reuse rules, and its per-frame snapshot hashes
//! replay across runs and worker thread counts.

use nightwatch::server::*;

const FRAMES: u64 = 400; // 20 seconds of 50 ms frames
const SEED: u64 = 0x005e_edb0;

fn hashes(seed: u64) -> (Vec<SnapshotRecord>, String) {
    let app = run_frames(seed, 4, FRAMES);
    let log = app.world().resource::<ServerLog>();
    let last = log.snapshots.last().unwrap();
    let line = format!("HASH {} {} {}", last.hash, last.live, log.spawns.len());
    (log.snapshots.clone(), line)
}

#[test]
fn child_print_hash() {
    let Ok(threads) = std::env::var("QUASAR_GATE_THREADS") else {
        return;
    };
    quasar_runtime::init_worker_pool(threads.parse().unwrap());
    println!("{}", hashes(SEED).1);
}

#[test]
fn the_pool_fills_runs_in_slot_order_and_reuses_slots_by_g_spawn_rules() {
    let app = run_frames(SEED, 4, FRAMES);
    let log = app.world().resource::<ServerLog>();
    assert_eq!(log.snapshots.len(), FRAMES as usize);
    // Clients in 0..4, the rest dynamic from 64: full means 4 + 960.
    assert_eq!(
        log.peak,
        4 + CAPACITY - MAX_CLIENTS,
        "the pool reaches capacity"
    );
    assert!(log.refused > 0, "spawns are refused while full");
    // Slot order, including entities spawned mid-frame into later slots.
    assert!(log.visits.windows(2).all(|w| w[0] < w[1]));
    assert!(log.visits.len() > 900);
    // G_Spawn: lowest free slot not freed in the last second; while every
    // free slot is that fresh, the lowest free slot. The delay is off for
    // the first two seconds.
    let mut reused = 0;
    let mut fresh_fallbacks = 0;
    for s in &log.spawns {
        assert!(s.slot >= MAX_CLIENTS);
        let expected = if s.time < 2000 {
            s.lowest_free
        } else {
            s.lowest_stale.or(s.lowest_free)
        };
        assert_eq!(Some(s.slot), expected, "{s:?}");
        if let Some(f) = s.freed_at {
            reused += 1;
            if s.time >= 2000 && s.time - f < 1000 {
                fresh_fallbacks += 1;
            }
        }
    }
    assert!(reused > 1000, "slots are reused ({reused})");
    let delayed = log
        .spawns
        .iter()
        .filter(|s| s.lowest_stale.is_some() && s.lowest_stale != s.lowest_free)
        .count();
    assert!(delayed > 0, "the reuse delay skipped fresh slots");
    // Under a full pool every free slot can be fresh; G_Spawn then takes it.
    assert!(
        fresh_fallbacks > 0,
        "fresh slots are taken when nothing else is free"
    );
}

#[test]
fn snapshots_replay_across_runs_seeds_and_thread_counts() {
    let (a, line) = hashes(SEED);
    let (b, line_b) = hashes(SEED);
    assert_eq!(a, b, "two runs diverged");
    assert_eq!(line, line_b);
    let (c, _) = hashes(SEED + 1);
    assert_ne!(a.last(), c.last(), "seeds matter");
    for threads in [1, 2, 4] {
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "child_print_hash",
                "--exact",
                "--nocapture",
                "--test-threads=1",
            ])
            .env("QUASAR_GATE_THREADS", threads.to_string())
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&out.stdout);
        let lines: Vec<&str> = text
            .lines()
            .filter_map(|l| l.find("HASH ").map(|at| &l[at..]))
            .collect();
        assert_eq!(lines.len(), 1, "{threads} threads: {text}");
        for l in lines {
            assert_eq!(l, line, "{threads} threads diverged");
        }
    }
}
