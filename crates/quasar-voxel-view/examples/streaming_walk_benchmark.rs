//! `VisibilityGraph` while a world streams: does any one step stall a frame?
//!
//! ```text
//! cargo run --release -p quasar-voxel-view --example streaming_walk_benchmark [-- --check]
//! ```
//!
//! Worlds of 33 x 33 and 65 x 65 columns, 24 chunks high, on the move: each
//! of 64 steps removes the slab of chunks behind, adds one ahead and walks
//! everything. "diagonal" steps sideways too, "shuffled" loaded its first
//! chunks in random order. Every step is timed in several identical runs and
//! keeps its fastest time, so that a longest step is the graph's doing and
//! not the machine's. Prints JSON; with `--check`, exits non-zero when the
//! longest walk or slab swap is more than 3x the median one.
use quasar_core::Rng;
use quasar_math::IVec3;
use quasar_voxel_view::{Connectivity, TraversalPolicy, VisibilityGraph};
use std::time::Instant;

const HEIGHT: i32 = 24;
const STEPS: usize = 64;
const RUNS: usize = 5;

struct Everything;
impl TraversalPolicy for Everything {}

/// Milliseconds spent swapping slabs and walking, per step.
fn run(half: i32, side_step: i32, shuffled: bool) -> Vec<[f64; 2]> {
    let mut graph = VisibilityGraph::new();
    let mut chunks = Vec::new();
    for x in -half..=half {
        for z in -half..=half {
            chunks.extend((0..HEIGHT).map(|y| IVec3::new(x, y, z)));
        }
    }
    if shuffled {
        let mut rng = Rng::seed_from_u64(7);
        for i in (1..chunks.len()).rev() {
            chunks.swap(i, rng.range_u32(0..i as u32 + 1) as usize);
        }
    }
    for &chunk in &chunks {
        graph.set(chunk, Connectivity::ALL);
    }
    let expected = chunks.len();
    let mut centre = IVec3::new(0, HEIGHT / 2, 0);
    let mut walked = 0;
    graph.traverse_each(&[(centre, 0)], &Everything, |_| walked += 1);
    assert_eq!(walked, expected);
    let slab = |x: i32, z: Option<i32>, centre: IVec3| {
        (-half..=half).flat_map(move |i| {
            (0..HEIGHT).map(move |y| match z {
                None => IVec3::new(x, y, centre.z + i),
                Some(z) => IVec3::new(centre.x + i, y, z),
            })
        })
    };
    (0..STEPS)
        .map(|_| {
            let t = Instant::now();
            slab(centre.x - half, None, centre).for_each(|c| graph.remove(c));
            centre.x += 1;
            slab(centre.x + half, None, centre).for_each(|c| graph.set(c, Connectivity::ALL));
            if side_step != 0 {
                slab(0, Some(centre.z - half), centre).for_each(|c| graph.remove(c));
                centre.z += side_step;
                slab(0, Some(centre.z + half), centre)
                    .for_each(|c| graph.set(c, Connectivity::ALL));
            }
            let swap = t.elapsed();
            let t = Instant::now();
            let mut walked = 0;
            graph.traverse_each(&[(centre, 0)], &Everything, |_| walked += 1);
            let walk = t.elapsed();
            assert_eq!(walked, expected, "every loaded chunk is walked");
            [swap, walk].map(|t| t.as_secs_f64() * 1e3)
        })
        .collect()
}

fn main() {
    let check = std::env::args().any(|a| a == "--check");
    let mut ok = true;
    let mut cases = Vec::new();
    for (name, half, side_step, shuffled) in [
        ("33 wide", 16, 0, false),
        ("65 wide", 32, 0, false),
        ("65 wide, diagonal", 32, 1, false),
        ("65 wide, shuffled", 32, 0, true),
    ] {
        let mut best = vec![[f64::INFINITY; 2]; STEPS];
        for _ in 0..RUNS {
            for (best, now) in best.iter_mut().zip(run(half, side_step, shuffled)) {
                *best = [best[0].min(now[0]), best[1].min(now[1])];
            }
        }
        let mut figures = Vec::new();
        for (part, what) in ["swap", "walk"].into_iter().enumerate() {
            let mut times: Vec<f64> = best.iter().map(|b| b[part]).collect();
            times.sort_by(f64::total_cmp);
            let (median, longest) = (times[STEPS / 2], times[STEPS - 1]);
            ok &= longest <= 3.0 * median;
            figures.push(format!(
                "\"{what}_median_ms\":{median:.3},\"{what}_longest_ms\":{longest:.3}"
            ));
        }
        cases.push(format!("{{\"case\":\"{name}\",{}}}", figures.join(",")));
    }
    println!("[{}]", cases.join(",\n "));
    if check && !ok {
        eprintln!("streaming walk benchmark: one step takes over 3x the median step");
        std::process::exit(1);
    }
}
