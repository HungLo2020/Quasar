//! The light of single grids, and of several in one place.
use quasar_math::{IVec3, Quat, Vec3};
use quasar_voxel::{ChannelId, ChunkLayout, Cube16, Face, LightBrick, Schema, StorageKind, Volume};
use quasar_voxel_world::*;

const STONE: u32 = 1;
const LAMP: u32 = 2;
const RED: u32 = 3;
const LEAVES: u32 = 4;
const SLAB: u32 = 5;

struct Blocks;
impl LightProperties for Blocks {
    fn opacity(&self, block: u32, _: LightKind) -> u8 {
        match block {
            STONE => 15,
            LEAVES => 3,
            _ => 0,
        }
    }
    fn emission(&self, block: u32, channel: usize) -> u8 {
        match (block, channel) {
            (LAMP, _) => 14,
            (RED, 0) => 12,
            _ => 0,
        }
    }
    fn has_face_blocking(&self) -> bool {
        true
    }
    fn blocks_face(&self, block: u32, face: Face) -> bool {
        block == SLAB && face == Face::NegY
    }
}

fn config(colors: usize) -> LightConfig {
    LightConfig {
        block_channels: colors,
        ..LightConfig::default()
    }
}

fn grid(blocks: &[(IVec3, u32)]) -> (Volume<Cube16>, ChannelId<u32>) {
    let mut schema = Schema::new();
    let block = schema.channel("block", StorageKind::Paletted, 0u32);
    let mut volume = Volume::new(schema);
    for (at, id) in blocks {
        volume.set(block, *at, *id);
    }
    (volume, block)
}

/// The blocks from `a` to `b` that are `at` its sides.
fn shell(a: IVec3, b: IVec3) -> Vec<(IVec3, u32)> {
    let mut out = Vec::new();
    for z in a.z..=b.z {
        for y in a.y..=b.y {
            for x in a.x..=b.x {
                let p = IVec3::new(x, y, z);
                if p.cmpeq(a).any() || p.cmpeq(b).any() {
                    out.push((p, STONE));
                }
            }
        }
    }
    out
}

fn lit(blocks: &[(IVec3, u32)], colors: usize, up: Vec3) -> GridLight<Cube16> {
    let (volume, block) = grid(blocks);
    let mut light = GridLight::new(config(colors));
    light.update(&volume, block, &Blocks, up);
    light
}

/// A few numbers in a row that look random.
struct Dice(u32);
impl Dice {
    fn roll(&mut self, sides: u32) -> u32 {
        self.0 = self.0.wrapping_mul(1664525).wrapping_add(1013904223);
        (self.0 >> 16) % sides
    }
    fn cell(&mut self, size: IVec3) -> IVec3 {
        let mut one = |n: i32| self.roll(n as u32) as i32;
        IVec3::new(one(size.x), one(size.y), one(size.z))
    }
}

fn everywhere(light: &GridLight<Cube16>) -> Vec<LightAt> {
    let (min, max) = light.chunks();
    let (min, max) = (min * 16, max * 16);
    let mut out = Vec::new();
    for z in min.z..max.z {
        for y in min.y..max.y {
            for x in min.x..max.x {
                out.push(light.at(IVec3::new(x, y, z).as_vec3() + 0.5));
            }
        }
    }
    out
}

#[test]
fn it_is_the_light_of_a_world_with_only_that_grid() {
    let mut blocks = shell(IVec3::new(2, 3, 2), IVec3::new(20, 11, 18));
    blocks.retain(|(p, _)| *p != IVec3::new(9, 4, 2) && *p != IVec3::new(12, 11, 9));
    let more = [
        (IVec3::new(5, 5, 5), LAMP),
        (IVec3::new(18, 5, 15), RED),
        (IVec3::new(12, 13, 9), LEAVES),
        (IVec3::new(9, 8, 9), SLAB),
        (IVec3::new(24, 5, 5), SLAB),
    ];
    blocks.extend(more);
    let light = lit(&blocks, 3, Vec3::Y);

    // The same in a world, lit by the engine for those.
    let mut schema = Schema::new();
    let block = schema.channel("block", StorageKind::Paletted, 0u32);
    let color = |s: &mut Schema, name| s.derived_channel::<u8>(name, StorageKind::Nibble, 0u8);
    let channels = LightChannels {
        block,
        block_light: ["r", "g", "b"].map(|n| color(&mut schema, n)).to_vec(),
        sky_light: Some(color(&mut schema, "sky")),
    };
    let mut world = Volume::<Cube16>::new(schema);
    let (min, max) = light.chunks();
    let mut chunks = Vec::new();
    for z in min.z..max.z {
        for y in min.y..max.y {
            for x in min.x..max.x {
                chunks.push(IVec3::new(x, y, z));
                world.ensure_chunk(IVec3::new(x, y, z));
            }
        }
    }
    for (at, id) in &blocks {
        world.set(block, *at, *id);
    }
    LightEngine::new(config(3)).light_chunks(&mut world, &channels, &Blocks, &chunks);
    for chunk in chunks {
        for i in 0..Cube16::VOLUME {
            let cell = Cube16::origin(chunk) + Cube16::local(i).as_ivec3();
            let of = |c: ChannelId<u8>| world.get(c, cell);
            let [r, g, b] = [0, 1, 2].map(|i| of(channels.block_light[i]));
            let want = [r, g, b, of(channels.sky_light.unwrap())];
            assert_eq!(light.level(cell), Some(want), "{cell}");
        }
    }
}

#[test]
fn edits_end_in_the_same_light_as_a_new_start() {
    let mut dice = Dice(7);
    let size = IVec3::new(20, 14, 18);
    let (mut volume, block) = grid(&shell(IVec3::ZERO, size - 1));
    let mut light = GridLight::new(config(3));
    let mut up = Vec3::Y;
    light.update(&volume, block, &Blocks, up);
    light.take_changed();
    let mut shown: std::collections::BTreeMap<[i32; 3], Option<LightBrick>> = Default::default();
    let mut show = |light: &mut GridLight<Cube16>| {
        for chunk in light.take_changed() {
            shown.insert(chunk.to_array(), light.brick(chunk));
        }
        shown.clone()
    };
    let (min, max) = light.chunks();
    assert_eq!((min, max), (-IVec3::ONE, IVec3::new(3, 2, 3)));
    for round in 0..40 {
        for _ in 0..1 + dice.roll(4) {
            let at = dice.cell(size);
            volume.set(block, at, dice.roll(6));
        }
        if round % 13 == 12 {
            up = [Vec3::X, Vec3::NEG_Y, Vec3::Z][round / 13];
        }
        light.update(&volume, block, &Blocks, up);
        let mut fresh = GridLight::new(config(3));
        // It starts with the sky above, and turns if it has to.
        fresh.update(&volume, block, &Blocks, up);
        assert!(everywhere(&light) == everywhere(&fresh), "round {round}");
        for (chunk, brick) in show(&mut light) {
            assert!(brick == fresh.brick(chunk.into()), "{chunk:?}");
        }
    }
    // Nothing new, nothing to do.
    assert_eq!(light.update(&volume, block, &Blocks, up), 0);
    assert_eq!(light.take_changed(), []);
}

#[test]
fn a_new_far_part_makes_room_and_an_empty_grid_has_no_light() {
    let (mut volume, block) = grid(&[(IVec3::ZERO, STONE)]);
    let mut light = GridLight::new(config(1));
    light.update(&volume, block, &Blocks, Vec3::Y);
    assert_eq!(light.level(IVec3::X * 40), None);
    volume.set(block, IVec3::X * 40, LAMP);
    light.update(&volume, block, &Blocks, Vec3::Y);
    assert_eq!(light.level(IVec3::X * 41), Some([13, 13, 13, 15]));
    light.take_changed();
    volume.set(block, IVec3::X * 40, 0);
    volume.set(block, IVec3::ZERO, 0);
    light.update(&volume, block, &Blocks, Vec3::Y);
    let changed = light.take_changed();
    assert!(changed.contains(&IVec3::new(2, 0, 0)));
    assert!(changed.iter().all(|c| light.brick(*c).is_none()));
}

#[test]
fn light_from_outside_gets_in_through_openings_whichever_way_is_up() {
    let door = IVec3::new(0, 4, 4);
    let mut blocks = shell(IVec3::ZERO, IVec3::splat(8));
    let middle = Vec3::splat(4.5);
    assert_eq!(lit(&blocks, 1, Vec3::Y).at(middle).open, 0);
    blocks.retain(|(p, _)| *p != door);
    for up in [Vec3::Y, Vec3::NEG_Y, Vec3::X] {
        let light = lit(&blocks, 1, up);
        // In line with the door, beside that, and out in the open below.
        assert_eq!(light.at(middle).open, 15);
        assert_eq!(light.at(middle + Vec3::Y * 2.0).open, 13);
        assert_eq!(light.at(Vec3::new(4.5, -3.0, 4.5)).open, 15);
    }
}

#[test]
fn shade_falls_away_from_the_sky_and_far() {
    let mut plate = Vec::new();
    for i in 0..21 * 21 {
        plate.push((IVec3::new(i % 21, 0, i / 21), STONE));
    }
    let light = lit(&plate, 1, Vec3::Y);
    let sky = |x: f32, y: f32| light.at(Vec3::new(x, y, 10.5)).light[3];
    assert_eq!((sky(10.5, 1.5), sky(10.5, -0.5)), (15, 4));
    // The same from there on, and none beside it.
    assert_eq!((sky(10.5, -15.5), sky(10.5, -500.0)), (4, 4));
    assert_eq!((sky(60.0, -500.0), sky(10.5, 500.0)), (15, 15));
    // Tilted a little it is still the same side.
    let up = Quat::from_rotation_z(0.6) * Vec3::Y;
    assert_eq!(
        lit(&plate, 1, up).at(Vec3::new(10.5, -0.5, 10.5)).light[3],
        4
    );
    // Upside down.
    let light = lit(&plate, 1, Vec3::NEG_Y);
    assert_eq!(light.at(Vec3::new(10.5, 1.5, 10.5)).light[3], 4);
}

#[test]
fn light_of_several_grids_adds_up() {
    let night = LightAt::baked([0, 3, 0, 4]);
    let lamp = LightAt {
        light: [9, 2, 0, 15],
        open: 15,
    };
    assert_eq!(night.with(&lamp, 15).light, [9, 3, 0, 4]);
    // Shade on shade.
    let shade = LightAt {
        light: [0, 0, 0, 13],
        open: 15,
    };
    let day = LightAt::baked([0, 0, 0, 15]);
    assert_eq!(day.with(&shade, 15).with(&shade, 15).light[3], 11);
    // Inside a hull less of a lamp outside gets there.
    let cabin = LightAt {
        light: [0, 0, 0, 2],
        open: 11,
    };
    assert_eq!(cabin.with(&lamp, 15).light, [5, 0, 0, 2]);
}

#[test]
fn a_grid_without_a_sky_shades_nothing() {
    let (volume, block) = grid(&[(IVec3::ZERO, STONE)]);
    let mut light = GridLight::new(LightConfig {
        sky: None,
        ..config(1)
    });
    light.update(&volume, block, &Blocks, Vec3::Y);
    assert_eq!(light.at(Vec3::new(0.5, -0.5, 0.5)).light[3], 15);
    let brick = light.brick(IVec3::ZERO).unwrap();
    assert_ne!(brick.at(IVec3::ZERO) & LightBrick::BLOCKED, 0);
}

#[test]
fn near_light_hands_over_what_is_new_nearest_first() {
    let mut near = NearLight::default();
    let mut numbers = std::collections::HashMap::new();
    let boxes = [(IVec3::ZERO, IVec3::new(5, 1, 1))];
    let x = |list: &[i32]| -> Vec<IVec3> { list.iter().map(|x| IVec3::X * *x).collect() };
    let loaded = |c: IVec3| (c.x != 4).then_some(1);
    assert_eq!(near.update(&boxes, 3, loaded), (x(&[2, 1, 3]), vec![]));
    assert_eq!(near.update(&boxes, 3, loaded), (x(&[0]), vec![]));
    assert_eq!(near.update(&boxes, 3, loaded), (vec![], vec![]));
    numbers.insert(3, 2);
    let changed = |c: IVec3| Some(numbers.get(&c.x).copied().unwrap_or(1));
    assert_eq!(near.update(&boxes, 9, changed), (x(&[3, 4]), vec![]));
    near.forget(IVec3::X);
    assert_eq!(near.update(&boxes, 9, changed), (x(&[1]), vec![]));
    let moved = [(IVec3::X * 3, IVec3::new(5, 1, 1))];
    assert_eq!(near.update(&moved, 9, changed), (vec![], x(&[0, 1, 2])));
    assert_eq!(near.update(&[], 9, changed), (vec![], x(&[3, 4])));
}

#[test]
fn a_grid_spread_too_far_has_no_light_until_it_is_smaller() {
    let far = IVec3::splat(1000);
    let (mut volume, block) = grid(&[(IVec3::ZERO, STONE), (far, STONE)]);
    let mut light = GridLight::<Cube16>::new(config(1));
    light.update(&volume, block, &Blocks, Vec3::Y);
    assert!(light.is_too_large());
    assert_eq!(light.level(IVec3::ZERO), None);
    volume.remove_chunk(Cube16::chunk_of(far));
    light.update(&volume, block, &Blocks, Vec3::Y);
    assert!(!light.is_too_large() && light.level(IVec3::ZERO).is_some());
}
