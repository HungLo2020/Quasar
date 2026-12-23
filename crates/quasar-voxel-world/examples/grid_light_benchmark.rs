//! What it costs to light ships in a world.
//!
//! ```text
//! cargo run --release -p quasar-voxel-world --example grid_light_benchmark [-- --check]
//! ```
//!
//! Five hollow hulls of 200 x 50 x 50 cells with decks and lamps fly side by
//! side at 50 cells a second through a world, at 60 ticks a second, turning
//! as they go. Each tick follows their light and hands over that of the
//! world near them, as a game does for its renderer. Prints the milliseconds
//! as JSON, also for making a hull's light the first time, for one block in
//! it that changes, and for a hull that tips onto its side. With `--check`,
//! exits non-zero when a tick in flight takes more than 4 ms on average
//! (about 1 ms on a machine that has nothing else to do).
use quasar_math::{DMat3, DQuat, DVec3, IVec3, Vec3};
use quasar_voxel::{ChannelId, ChunkLayout, Cube16, Schema, StorageKind, Volume};
use quasar_voxel_world::{
    GridLight, LightChannels, LightConfig, LightEngine, LightKind, LightProperties, NearLight,
};
use std::time::Instant;

const STONE: u32 = 1;
const LAMP: u32 = 2;
const SHIPS: usize = 5;
const TICKS: usize = 180;
const SIZE: IVec3 = IVec3::new(200, 50, 50);
/// The world's chunks of light that a tick makes at most.
const MOST: usize = 8;

struct Blocks;
impl LightProperties for Blocks {
    fn opacity(&self, block: u32, _: LightKind) -> u8 {
        if block == STONE { 15 } else { 0 }
    }
    fn emission(&self, block: u32, _: usize) -> u8 {
        if block == LAMP { 14 } else { 0 }
    }
}

fn schema() -> (Schema, LightChannels) {
    let mut schema = Schema::new();
    let block = schema.channel("block", StorageKind::Paletted, 0u32);
    let channels = LightChannels {
        block,
        block_light: vec![schema.derived_channel("lamps", StorageKind::Nibble, 0u8)],
        sky_light: Some(schema.derived_channel("sky", StorageKind::Nibble, 0u8)),
    };
    (schema, channels)
}

/// Hills with lamps on them, 32 x 8 x 32 chunks.
fn world(engine: &mut LightEngine) -> (Volume<Cube16>, LightChannels) {
    let (schema, channels) = schema();
    let mut volume = Volume::<Cube16>::new(schema);
    let mut chunks = Vec::new();
    for i in 0..32 * 32 * 8 {
        let at = IVec3::new(i % 32, i / 1024, i / 32 % 32);
        volume.ensure_chunk(at);
        for i in 0..Cube16::VOLUME {
            let cell = Cube16::origin(at) + Cube16::local(i).as_ivec3();
            let hill = (cell.x as f32 / 19.0).sin() * 9.0 + (cell.z as f32 / 13.0).cos() * 7.0;
            let over = cell.y - 24 - hill as i32;
            let lamp = over == 1 && cell.x % 23 == 5 && cell.z % 29 == 7;
            if over <= 0 || lamp {
                volume.set(channels.block, cell, if lamp { LAMP } else { STONE });
            }
        }
        chunks.push(at);
    }
    engine.light_chunks(&mut volume, &channels, &Blocks, &chunks);
    (volume, channels)
}

/// A hull with decks, doors in them and lamps below. How many blocks it has.
fn hull(schema: Schema, block: ChannelId<u32>) -> (Volume<Cube16>, usize) {
    let mut volume = Volume::new(schema);
    let mut blocks = 0;
    for z in 0..SIZE.z {
        for y in 0..SIZE.y {
            for x in 0..SIZE.x {
                let p = IVec3::new(x, y, z);
                let wall = p.cmpeq(IVec3::ZERO).any() || p.cmpeq(SIZE - 1).any();
                let window = y % 10 == 5 && x % 12 < 3;
                let deck = y % 10 == 0 && !(x % 20 < 2 && z % 20 < 2);
                let lamp = y % 10 == 9 && x % 16 == 8 && z % 16 == 8;
                if (wall && !window) || deck || lamp {
                    volume.set(block, p, if lamp { LAMP } else { STONE });
                    blocks += 1;
                }
            }
        }
    }
    (volume, blocks)
}

fn ms(since: Instant) -> f64 {
    since.elapsed().as_secs_f64() * 1e3
}

fn main() {
    let mut engine = LightEngine::new(LightConfig::default());
    let (world, channels) = world(&mut engine);
    let (hull_schema, hull_channels) = schema();
    let block = hull_channels.block;
    let (mut ship, blocks) = hull(hull_schema, block);

    let started = Instant::now();
    let mut lights: Vec<GridLight<Cube16>> = Vec::new();
    for _ in 0..SHIPS {
        let mut light = GridLight::new(LightConfig::default());
        light.update(&ship, block, &Blocks, Vec3::Y);
        lights.push(light);
    }
    let first = ms(started) / SHIPS as f64;
    let started = Instant::now();
    let changed = lights[0].take_changed();
    let bricks = changed.iter().filter_map(|c| lights[0].brick(*c)).count();
    let bricks_ms = ms(started);

    let mut near = NearLight::default();
    let (mut mean, mut longest, mut made) = (0.0f64, 0.0f64, 0);
    for tick in 0..TICKS {
        let time = tick as f64 / 60.0;
        let started = Instant::now();
        let mut boxes = Vec::new();
        for (i, light) in lights.iter_mut().enumerate() {
            let turn = DQuat::from_rotation_y(0.05 * time) * DQuat::from_rotation_x(0.1);
            let at = DVec3::new(20.0 + 50.0 * time, 40.0, 20.0 + 80.0 * i as f64);
            light.update(&ship, block, &Blocks, (turn.inverse() * DVec3::Y).as_vec3());
            // The world's chunks around the hull.
            let half = SIZE.as_dvec3() / 2.0;
            let turned = DMat3::from_quat(turn);
            let reach = turned.x_axis.abs() * half.x
                + turned.y_axis.abs() * half.y
                + turned.z_axis.abs() * half.z
                + 1.0;
            let middle = at + turn * half;
            let chunk = |p: DVec3| Cube16::chunk_of(p.floor().as_ivec3());
            boxes.push((chunk(middle - reach), chunk(middle + reach) + 1));
        }
        let revision = |c: IVec3| world.chunk(c).map(|c| c.revision());
        let (new, _) = near.update(&boxes, MOST, revision);
        for chunk in new {
            let brick = engine.brick(&world, &channels, &Blocks, chunk);
            made += usize::from(std::hint::black_box(brick).is_some());
        }
        let took = ms(started);
        // The first ones fill the space around ships that were not there.
        if tick >= TICKS / 3 {
            mean += took / (TICKS - TICKS / 3) as f64;
            longest = longest.max(took);
        }
    }

    let cell = IVec3::new(100, 20, 25);
    let started = Instant::now();
    ship.set(block, cell, 0);
    lights[0].update(&ship, block, &Blocks, Vec3::Y);
    let edit = ms(started);
    let started = Instant::now();
    lights[0].update(&ship, block, &Blocks, Vec3::Z);
    let tip = ms(started);
    println!(
        "{{\n  \"ships\": {SHIPS}, \"blocks_each\": {blocks},\n  \"flying_ms\": {mean:.3}, \"flying_longest_ms\": {longest:.3}, \"world_chunks\": {made},\n  \"first_light_ms\": {first:.1}, \"bricks\": {bricks}, \"bricks_ms\": {bricks_ms:.1},\n  \"one_block_ms\": {edit:.3}, \"tip_over_ms\": {tip:.1}\n}}"
    );
    if std::env::args().any(|a| a == "--check") && mean > 4.0 {
        eprintln!("a tick with {SHIPS} ships took {mean:.2} ms");
        std::process::exit(1);
    }
}
