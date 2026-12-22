//! Engine gate 1: the voxel fixture's 20 Hz server tick on quasar-runtime
//! replays bit-identically across runs and worker thread counts.

use quasar_components::{Transform, Turn};
use quasar_ecs::prelude::*;
use quasar_runtime::determinism::state_hash;
use quasar_runtime::prelude::*;
use voxel_blocks::creatures::Breeds;
use voxel_blocks::server::{ServerSettings, run_ticks};

const TICKS: u64 = 400;

fn settings(workers: usize) -> ServerSettings {
    ServerSettings {
        seed: 0x00c0_ffee,
        radius: 2,
        workers,
        autoplay: true,
    }
}

fn run(workers: usize) -> (TickJournal, String) {
    let mut app = run_ticks(settings(workers), TICKS);
    let journal = app.world().resource::<TickJournal>().clone();
    let hash = state_hash(app.world_mut());
    let line = format!("HASH {hash} {}", journal.last().unwrap().total);
    (journal, line)
}

/// Child mode: one run with a given worker pool size (the ECS pool is
/// process-wide, so each thread count needs its own process).
#[test]
fn child_print_hash() {
    let Ok(threads) = std::env::var("QUASAR_GATE_THREADS") else {
        return;
    };
    let threads: usize = threads.parse().unwrap();
    quasar_runtime::init_worker_pool(threads);
    for _ in 0..2 {
        let (_, line) = run(threads);
        println!("{line}");
    }
}

#[test]
fn server_ticks_replay_across_runs_and_thread_counts() {
    let (a, line_a) = run(2);
    let (b, line_b) = run(2);
    assert_eq!(a.records().len(), TICKS as usize);
    assert_eq!(a.first_divergence(&b), None, "two runs diverged");
    assert_eq!(line_a, line_b);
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
        assert_eq!(lines.len(), 2, "{threads} threads: {text}");
        for line in lines {
            assert_eq!(line, line_a, "{threads} threads diverged");
        }
    }
}

#[test]
fn mice_come_and_go() {
    let mut app = run_ticks(settings(2), TICKS);
    let world = app.world_mut();
    let mut mice = world.query_filtered::<(&Turn, &Transform), With<Breeds>>();
    let mice: Vec<_> = mice.iter(world).collect();
    assert!(mice.len() >= 5, "only {} mice", mice.len());
    // Turns are never given out again, so some are gone.
    let last = mice.iter().map(|(turn, _)| turn.0).max().unwrap();
    assert!(last as usize > mice.len() + 1, "all {last} still live");
    for (_, at) in mice {
        assert!((0.0..256.0).contains(&at.translation.y), "{at:?}");
    }
}

#[test]
fn a_different_seed_diverges() {
    let (a, _) = run(2);
    let mut other = settings(2);
    other.seed ^= 1;
    let app = run_ticks(other, 40);
    let b = app.world().resource::<TickJournal>();
    assert!(a.first_divergence(b).is_some());
}
