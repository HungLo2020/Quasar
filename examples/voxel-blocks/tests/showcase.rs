//! The showcase (`--showcase`): coloured light, water that flows, plants
//! and biomes, and the coloured-light vertex format.
use quasar_math::{IVec3, Vec2, Vec3};
use quasar_voxel::{AIR, EditBatch, Orientation};
use quasar_voxel_mesh::{FineShade, Quad};
use voxel_blocks::session::Session;
use voxel_blocks::settings::Settings;
use voxel_blocks::showcase::{FALLING, SOURCE};
use voxel_blocks::world::Input;

fn showcase_world(seed: u64, radius: i32) -> Session {
    Session::of(Settings {
        showcase: true,
        seed,
        radius,
        workers: 2,
        ..Settings::default()
    })
}

/// Every light channel of every loaded cell equals a full recompute.
fn assert_light_matches_reference(world: &Session) {
    let reference = world.reference_light();
    let channels: Vec<_> = std::iter::once(world.rules.ch.sky_light)
        .chain(world.rules.ch.block_lights())
        .collect();
    for (cx, cz) in world.columns() {
        for y in 0..world.rules.top() {
            for z in 0..16 {
                for x in 0..16 {
                    let p = IVec3::new(cx * 16 + x, y, cz * 16 + z);
                    for &channel in &channels {
                        assert_eq!(
                            world.volume().get(channel, p),
                            reference.get(channel, p),
                            "light at {p}"
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn the_showcase_terrain_has_seas_plants_and_biomes() {
    let world = showcase_world(0xb10c, 3);
    let s = world.rules.ch.showcase.expect("showcase channels");
    assert_eq!(world.rules.ch.block_lights().len(), 3, "red, green, blue");
    let b = world.rules.content.blocks;
    let (mut water, mut plants) = (0, 0);
    let mut biomes = std::collections::BTreeSet::new();
    for (cx, cz) in world.columns() {
        for z in 0..16 {
            for x in 0..16 {
                let (wx, wz) = (cx * 16 + x, cz * 16 + z);
                let ground = world.rules.terrain.height(wx, wz);
                let above = IVec3::new(wx, ground + 1, wz);
                let block = world.volume().get(world.rules.ch.block, above);
                if block == b.water {
                    water += 1;
                    assert_eq!(world.volume().get(s.level, above), SOURCE, "still sea");
                    assert!(ground < world.rules.terrain.shape.sea);
                }
                if block == b.tuft || block == b.flower {
                    plants += 1;
                }
                // The coarse channel holds the biome of each 4x4 column.
                let biome = world.volume().get(s.biome, above);
                let centre = |v: i32| v.div_euclid(4) * 4 + 2;
                assert_eq!(biome, world.rules.terrain.biome(centre(wx), centre(wz)));
                biomes.insert(biome);
            }
        }
    }
    assert!(water > 100, "seas fill the low ground ({water})");
    assert!(plants > 50, "grass tufts and flowers ({plants})");
    assert!(biomes.len() >= 2, "more than one biome ({biomes:?})");
    // The biome channel stores one value per 4x4x4 cells.
    assert_eq!(s.biome.shift(), 2);
}

#[test]
fn coloured_lamps_light_each_channel_and_tinted_glass_filters_it() {
    let mut world = showcase_world(11, 2);
    let b = world.rules.content.blocks;
    let [red, green, blue] = world.rules.ch.block_lights()[..] else {
        panic!("three light channels");
    };
    // A sealed pocket underground, lit by a red lamp.
    let centre = IVec3::new(8, 6, 8);
    let mut batch = EditBatch::new();
    batch.fill(
        world.rules.ch.block,
        centre - IVec3::new(4, 2, 2),
        centre + IVec3::new(4, 2, 2),
        b.stone,
    );
    batch.fill(
        world.rules.ch.block,
        centre - IVec3::new(3, 1, 1),
        centre + IVec3::new(3, 1, 1),
        AIR,
    );
    world.apply(&batch);
    let mut place = EditBatch::new();
    world
        .rules
        .content
        .catalog
        .place(
            &mut place,
            world.volume(),
            world.rules.ch.blocks(),
            b.red_lamp,
            Orientation::IDENTITY,
            centre,
        )
        .unwrap();
    world.apply(&place);
    let next = centre + IVec3::X;
    let light = |world: &Session, p| [red, green, blue].map(|c| world.volume().get(c, p));
    // The red lamp gives off [15, 3, 2].
    assert_eq!(light(&world, next), [14, 2, 1]);
    assert_eq!(light(&world, centre + IVec3::new(3, 0, 0)), [12, 0, 0]);
    // Rose glass ([0, 5, 3] extra loss) lets red through and holds back
    // green and blue: a white lamp behind it shines pink.
    let mut wall = EditBatch::new();
    wall.fill(
        world.rules.ch.block,
        centre + IVec3::new(-2, -1, -1),
        centre + IVec3::new(-2, 1, 1),
        b.rose_glass,
    );
    wall.set(world.rules.ch.block, centre, b.glowstone);
    world.apply(&wall);
    let beyond = centre + IVec3::new(-3, 0, 0);
    let [r, g, bl] = light(&world, beyond);
    assert_eq!(r, 12, "red passes the glass at the normal cost");
    assert!(
        g < r && bl < r && g < bl,
        "green is held back most: {r} {g} {bl}"
    );
    assert_light_matches_reference(&world);
}

#[test]
fn the_garden_spring_falls_spreads_and_settles() {
    let mut world = showcase_world(0xb10c, 3);
    let level = world.rules.ch.showcase.unwrap().level;
    let water = world.rules.content.blocks.water;
    world.update(Input::default());
    // The garden is built once its ground has loaded.
    let floor_y = (0..world.rules.top())
        .rev()
        .find(|&y| {
            let p = world.position().floor().as_ivec3();
            world.volume().get(world.rules.ch.block, p.with_y(y)) != AIR
        })
        .unwrap();
    assert!(world.player().flying, "the player overlooks the garden");
    assert!(world.position().y > floor_y as f32);
    for _ in 0..600 {
        world.update(Input::default());
    }
    // Count the water the spring made: falling columns and flowing cells
    // that thin out away from the falls.
    let (mut falling, mut flowing, mut sources) = (0, 0, 0);
    let mut levels = std::collections::BTreeSet::new();
    for c in world.volume().edited_chunks() {
        for i in 0..4096 {
            let p =
                c * 16 + <quasar_voxel::Cube16 as quasar_voxel::ChunkLayout>::local(i).as_ivec3();
            if world.volume().get(world.rules.ch.block, p) != water {
                continue;
            }
            match world.volume().get(level, p) {
                SOURCE => sources += 1,
                FALLING => falling += 1,
                l => {
                    assert!((1..FALLING).contains(&l));
                    flowing += 1;
                    levels.insert(l);
                }
            }
        }
    }
    assert!(sources >= 1, "the spring stays");
    assert!(falling >= 3, "water falls down the pillar ({falling})");
    assert!(flowing >= 20, "and spreads over the terrace ({flowing})");
    assert!(levels.len() >= 4, "thinning out as it goes ({levels:?})");
    // Settled: another flow step changes nothing.
    let hash = world.state_hash();
    for _ in 0..30 {
        world.update(Input::default());
    }
    assert_eq!(world.state_hash(), hash, "the water has settled");
    assert_light_matches_reference(&world);
}

#[test]
fn removing_the_spring_drains_the_water() {
    let mut world = showcase_world(0xb10c, 3);
    let level = world.rules.ch.showcase.unwrap().level;
    let water = world.rules.content.blocks.water;
    for _ in 0..400 {
        world.update(Input::default());
    }
    let count = |world: &Session| {
        world
            .volume()
            .edited_chunks()
            .into_iter()
            .flat_map(|c| {
                (0..4096).map(move |i| {
                    c * 16
                        + <quasar_voxel::Cube16 as quasar_voxel::ChunkLayout>::local(i).as_ivec3()
                })
            })
            .filter(|&p| {
                world.volume().get(world.rules.ch.block, p) == water
                    && world.volume().get(level, p) != SOURCE
            })
            .count()
    };
    let before = count(&world);
    let spring: Vec<IVec3> = world
        .volume()
        .edited_chunks()
        .into_iter()
        .flat_map(|c| {
            (0..4096).map(move |i| {
                c * 16 + <quasar_voxel::Cube16 as quasar_voxel::ChunkLayout>::local(i).as_ivec3()
            })
        })
        .filter(|&p| {
            world.volume().get(world.rules.ch.block, p) == water
                && world.volume().get(level, p) == SOURCE
                && world.volume().get(world.rules.ch.block, p - IVec3::Y)
                    == world.rules.content.blocks.stone
        })
        .collect();
    assert_eq!(spring.len(), 1);
    let mut batch = EditBatch::new();
    batch.set(world.rules.ch.block, spring[0], AIR);
    batch.set(level, spring[0], 0u8);
    world.apply(&batch);
    for _ in 0..400 {
        world.update(Input::default());
    }
    assert!(before > 20);
    assert_eq!(count(&world), 0, "all {before} flowing cells drained");
}

#[test]
fn the_vertex_format_packs_fine_coloured_light_per_corner() {
    let format = quasar_render_voxel::colored_light_format();
    assert_eq!(format.words_per_quad, 24);
    let quad = |flipped| Quad {
        positions: [Vec3::ZERO, Vec3::X, Vec3::new(1.0, 1.0, 0.0), Vec3::Y],
        normal: Vec3::NEG_Z,
        face: None,
        uv: [Vec2::new(0.0, 1.0), Vec2::ONE, Vec2::X, Vec2::ZERO],
        material: 7,
        ao: [3; 4],
        light: [0; 4],
        tint: u32::MAX,
        colors: None,
        user: 0,
        flipped,
        size: [1, 1],
        fine: Some(FineShade {
            ao: [1.0, 0.5, 1.0, 1.0],
            light: [
                [15.0, 0.0, 0.0, 0.0],
                [0.0, 15.0, 0.0, 0.0],
                [0.0, 0.0, 15.0, 0.0],
                [0.0, 0.0, 0.0, 15.0],
            ],
        }),
    };
    let mut words = Vec::new();
    (format.encode)(&quad(false), &mut words);
    assert_eq!(words.len(), 24);
    assert_eq!(words[17], 7, "material");
    assert_eq!(
        &words[18..22],
        &[0xff, 0xff00, 0xff_0000, 0xff00_0000],
        "rgb+sky per corner"
    );
    assert_eq!(words[22], 0xffff_80ff, "ambient occlusion per corner");
    assert_eq!(words[23], u32::MAX, "tint");
    // A flipped quad starts one corner on, so it splits on the other diagonal.
    let mut flipped = Vec::new();
    (format.encode)(&quad(true), &mut flipped);
    assert_eq!(flipped[18], words[19]);
    assert_eq!(&flipped[0..3], &words[3..6]);
}
