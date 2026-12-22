//! A flood in blocks: a lake of 24 x 12 x 24 over a cavern, opened at the
//! bottom.
//!
//! ```text
//! cargo run --release -p quasar-voxel --features liquid --example liquid_benchmark [-- --check]
//! ```
//!
//! Prints JSON. With `--check`, exits non-zero when a drop is lost, the water
//! never gets still, still water takes work, or a tick of 4,000 cells takes
//! more than 8 ms (99 in 100 of them; about 1 ms on a quiet machine).
use quasar_liquid::{FULL, Flow, Layout, Liquid, LiquidSpace, Liquids};
use quasar_math::IVec3;
use quasar_voxel::{Cube16, LiquidVoxels, Schema, StorageKind, Volume};
use std::time::Instant;

const WORK: usize = 4000;

fn solid(p: IVec3) -> bool {
    let within = |a: i32, b: i32, v: i32| (a..b).contains(&v);
    let lake = within(20, 44, p.x) && within(20, 44, p.z) && within(34, 60, p.y);
    let pillar = p.x % 16 < 3 && p.z % 16 < 3;
    let cavern = within(8, 56, p.x) && within(8, 56, p.z) && within(2, 28, p.y) && !pillar;
    !(lake || cavern)
}

fn main() {
    let mut schema = Schema::new();
    let block = schema.channel("block", StorageKind::Paletted, 0u16);
    let liquid = schema.channel("liquid", StorageKind::Paletted, 0u16);
    let mut world = Volume::<Cube16>::new(schema);
    let mut total = 0u64;
    for y in 0..64 {
        for z in 0..64 {
            for x in 0..64 {
                let p = IVec3::new(x, y, z);
                world.set(block, p, u16::from(solid(p)));
                if !solid(p) && (34..46).contains(&y) {
                    world.set(liquid, p, Liquid::new(1, FULL).to_bits());
                    total += u64::from(FULL);
                }
            }
        }
    }
    let open = |world: &Volume<Cube16>, at| world.get(block, at) == 0;
    let mut liquids = Liquids::new(Layout::Voxels, vec![Flow::default()]);
    for y in 28..34 {
        for (x, z) in [(30, 30), (31, 30), (30, 31), (31, 31)] {
            world.set(block, IVec3::new(x, y, z), 0u16);
            let space = LiquidVoxels::new(&mut world, liquid, open);
            liquids.wake(&space, [x, y, z]);
        }
    }
    let mut times = Vec::new();
    let mut dirty = 0;
    while !liquids.is_still() && times.len() < 60_000 {
        let start = Instant::now();
        let mut space = LiquidVoxels::new(&mut world, liquid, open);
        liquids.tick(&mut space, WORK);
        dirty += space.into_dirty().len();
        times.push(start.elapsed().as_secs_f64() * 1e3);
    }
    let still = liquids.is_still();
    let mut space = LiquidVoxels::new(&mut world, liquid, open);
    let idle = liquids.tick(&mut space, WORK).work;
    let (mut after, mut above) = (0u64, 0u64);
    for y in 0..64 {
        for i in 0..64 * 64 {
            let amount = u64::from(space.liquid([i % 64, y, i / 64]).amount());
            after += amount;
            above += if y >= 34 { amount } else { 0 };
        }
    }
    let ticks = times.len();
    times.sort_by(f64::total_cmp);
    let (median, slow, worst) = (times[ticks / 2], times[ticks * 99 / 100], times[ticks - 1]);
    println!(
        "{{\"ticks\": {ticks}, \"median_ms\": {median:.3}, \"p99_ms\": {slow:.3}, \
         \"worst_ms\": {worst:.3}, \"before\": {total}, \"after\": {after}, \
         \"left_above\": {above}, \"chunks_a_tick\": {:.1}, \"still\": {still}}}",
        dirty as f64 / ticks as f64,
    );
    let fine = still && idle == 0 && after == total && above * 100 < total && slow <= 8.0;
    if std::env::args().any(|a| a == "--check") && !fine {
        eprintln!("liquid benchmark: outside of its targets");
        std::process::exit(1);
    }
}
