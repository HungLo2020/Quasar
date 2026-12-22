//! What it costs to light grids in a world.
//!
//! ```text
//! cargo run --release -p quasar-voxel-world --example grid_light_benchmark [-- --check]
//! ```
//!
//! A hull of stone with lamps in it, of three sizes, over a floor in a
//! world of 12 x 5 x 12 chunks: resting, flying at 12 cells a second and
//! turning on the spot at 60 ticks a second. Prints the microseconds a tick
//! takes as JSON. With `--check`, exits non-zero when 200 resting grids take
//! more than half a millisecond.
use quasar_math::{DQuat, DVec3, IVec3};
use quasar_voxel::{
    ChannelId, ChunkLayout, Cube16, GridId, GridTransform, Schema, StorageKind, Volume,
};
use quasar_voxel_world::grid_light::VolumeHost;
use quasar_voxel_world::{
    GridLight, GridPlace, LightChannels, LightConfig, LightEngine, LightKind, LightProperties,
    LitGrid, light_grids,
};
use std::time::Instant;

const STONE: u32 = 1;
const LAMP: u32 = 2;
const TICKS: usize = 120;

struct Blocks;
impl LightProperties for Blocks {
    fn opacity(&self, block: u32, _: LightKind) -> u8 {
        if block == STONE { 15 } else { 0 }
    }
    fn emission(&self, block: u32, _: usize) -> u8 {
        if block == LAMP { 14 } else { 0 }
    }
}

struct World {
    volume: Volume<Cube16>,
    engine: LightEngine,
    channels: LightChannels,
    schema: Schema,
}

fn world() -> World {
    let mut schema = Schema::new();
    let block = schema.channel("block", StorageKind::Paletted, 0u32);
    let channels = LightChannels {
        block,
        block_light: vec![schema.derived_channel("lamps", StorageKind::Nibble, 0u8)],
        sky_light: Some(schema.derived_channel("sky", StorageKind::Nibble, 0u8)),
    };
    let mut volume = Volume::<Cube16>::new(schema.clone());
    let mut chunks = Vec::new();
    for i in 0..12 * 12 * 5 {
        let at = IVec3::new(i % 12 - 6, i / 144, i / 12 % 12 - 6);
        volume.ensure_chunk(at);
        if at.y == 0 {
            for i in (0..Cube16::VOLUME).filter(|i| Cube16::local(*i).y < 4) {
                let cell = Cube16::origin(at) + Cube16::local(i).as_ivec3();
                volume.set(block, cell, STONE);
            }
        }
        chunks.push(at);
    }
    let mut engine = LightEngine::new(LightConfig::default());
    engine.light_chunks(&mut volume, &channels, &Blocks, &chunks);
    World {
        volume,
        engine,
        channels,
        schema,
    }
}

/// A box with walls one cell thick, a door and lamps along its middle.
fn hull(schema: &Schema, block: ChannelId<u32>, size: IVec3) -> (Volume<Cube16>, usize) {
    let mut volume = Volume::new(schema.clone());
    let mut blocks = 0;
    for z in 0..size.z {
        for y in 0..size.y {
            for x in 0..size.x {
                let p = IVec3::new(x, y, z);
                let wall = p.cmpeq(IVec3::ZERO).any() || p.cmpeq(size - 1).any();
                let door = z == 0 && (1..3).contains(&y) && x == size.x / 2;
                let lamp = x == size.x / 2 && y == size.y - 2 && z % 8 == 4;
                if (wall && !door) || lamp {
                    volume.set(block, p, if wall { STONE } else { LAMP });
                    blocks += 1;
                }
            }
        }
    }
    (volume, blocks)
}

/// The median and the longest of the ticks, in microseconds.
fn summary(mut ticks: Vec<f64>) -> (f64, f64) {
    ticks.sort_by(f64::total_cmp);
    (ticks[ticks.len() / 2], ticks[ticks.len() - 1])
}

fn run(size: IVec3, count: usize, at: impl Fn(usize, f64) -> GridTransform) -> (f64, f64) {
    let mut world = world();
    let block = world.channels.block;
    let (volume, _) = hull(&world.schema, block, size);
    let mut lights: Vec<GridLight<Cube16>> = (0..count)
        .map(|_| GridLight::new(LightConfig::default()))
        .collect();
    let mut ticks = Vec::new();
    for tick in 0..TICKS + 3 {
        let mut grids: Vec<LitGrid<'_, Cube16, u32>> = lights
            .iter_mut()
            .enumerate()
            .map(|(i, light)| LitGrid {
                id: GridId(i as u64 + 1),
                light,
                volume: &volume,
                block,
                props: &Blocks,
                place: GridPlace::new(at(i, tick as f64 / 60.0), 1.0),
            })
            .collect();
        let started = Instant::now();
        let mut host = VolumeHost::new(
            &mut world.volume,
            &mut world.engine,
            &world.channels,
            &Blocks,
        );
        light_grids(&mut host, GridPlace::default(), &mut grids);
        let took = started.elapsed().as_secs_f64() * 1e6;
        // The first ticks light everything.
        if tick >= 3 {
            ticks.push(took);
        }
        for light in &mut lights {
            for chunk in light.take_changed() {
                std::hint::black_box(light.brick(chunk));
            }
        }
    }
    summary(ticks)
}

fn main() {
    let turned = DQuat::from_rotation_y(0.4) * DQuat::from_rotation_x(0.1);
    let mut rows = Vec::new();
    let schema = world();
    for size in [
        IVec3::new(5, 5, 9),
        IVec3::new(12, 8, 24),
        IVec3::new(32, 16, 48),
    ] {
        let (_, blocks) = hull(&schema.schema, schema.channels.block, size);
        let start = DVec3::new(-20.0, 12.0, -30.0);
        let rest = run(size, 1, |_, _| GridTransform::new(start, turned));
        let fly = run(size, 1, |_, t| {
            GridTransform::new(start + DVec3::X * 12.0 * t, turned)
        });
        let turn = run(size, 1, |_, t| {
            GridTransform::new(start, DQuat::from_rotation_y(0.3 * t))
        });
        rows.push(format!(
            "    {{ \"size\": \"{}x{}x{}\", \"blocks\": {blocks}, \"rest_us\": {:.1}, \"fly_us\": {:.0}, \"fly_max_us\": {:.0}, \"turn_us\": {:.0}, \"turn_max_us\": {:.0} }}",
            size.x, size.y, size.z, rest.0, fly.0, fly.1, turn.0, turn.1
        ));
    }
    let many = run(IVec3::new(5, 5, 9), 200, |i, _| {
        let at = IVec3::new(i as i32 % 14 * 12 - 84, 10, i as i32 / 14 * 12 - 84);
        GridTransform::new(at.as_dvec3(), turned)
    });
    println!(
        "{{\n  \"hulls\": [\n{}\n  ],\n  \"200_resting_us\": {:.1}\n}}",
        rows.join(",\n"),
        many.0
    );
    if std::env::args().any(|a| a == "--check") && many.0 > 500.0 {
        eprintln!("200 resting grids took {:.0} us", many.0);
        std::process::exit(1);
    }
}
