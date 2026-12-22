//! Light between a world and the grids in it.
use quasar_math::{DQuat, DVec3, IVec3};
use quasar_voxel::{
    ChannelId, Cube8, Cube16, Face, GridId, GridTransform, LightBrick, Schema, StorageKind, Volume,
};
use quasar_voxel_world::grid_light::VolumeHost;
use quasar_voxel_world::*;

const STONE: u32 = 1;
const LAMP: u32 = 2;
const TORCH: u32 = 3;
const RED_GLASS: u32 = 4;
const WATER: u32 = 5;
const HALF: u32 = 6;

struct Blocks;
impl LightProperties for Blocks {
    fn opacity(&self, block: u32, light: LightKind) -> u8 {
        match (block, light) {
            (STONE | LAMP, _) => 15,
            (RED_GLASS, LightKind::Block(1 | 2)) => 15,
            (WATER, _) => 3,
            _ => 0,
        }
    }
    fn emission(&self, block: u32, channel: usize) -> u8 {
        match block {
            LAMP => 14,
            TORCH => [12, 9, 5][channel.min(2)],
            _ => 0,
        }
    }
    fn blocks_face(&self, block: u32, face: Face) -> bool {
        block == HALF && face == Face::NegY
    }
    fn has_face_blocking(&self) -> bool {
        true
    }
}

struct World {
    volume: Volume<Cube16>,
    engine: LightEngine,
    channels: LightChannels,
    schema: Schema,
}

impl World {
    /// Open air over 4x3x4 chunks.
    fn new(colors: usize) -> Self {
        let mut schema = Schema::new();
        let block = schema.channel("block", StorageKind::Paletted, 0u32);
        let block_light = (0..colors)
            .map(|i| schema.derived_channel(&format!("light{i}"), StorageKind::Nibble, 0u8))
            .collect();
        let channels = LightChannels {
            block,
            block_light,
            sky_light: Some(schema.derived_channel("sky", StorageKind::Nibble, 0u8)),
        };
        let mut volume = Volume::new(schema.clone());
        let mut chunks = Vec::new();
        for i in 0..48 {
            let c = IVec3::new(i % 4 - 2, i / 16 - 1, i / 4 % 4 - 2);
            volume.ensure_chunk(c);
            chunks.push(c);
        }
        let mut engine = LightEngine::new(LightConfig {
            block_channels: colors,
            ..LightConfig::default()
        });
        engine.light_chunks(&mut volume, &channels, &Blocks, &chunks);
        Self {
            volume,
            engine,
            channels,
            schema,
        }
    }

    fn set(&mut self, cell: IVec3, block: u32) {
        self.volume.set(self.channels.block, cell, block);
        self.engine
            .on_edit(&mut self.volume, &self.channels, &Blocks, &[cell]);
    }

    fn fill(&mut self, min: IVec3, max: IVec3, block: u32) {
        let cells: Vec<IVec3> = cells(min, max).collect();
        for c in &cells {
            self.volume.set(self.channels.block, *c, block);
        }
        self.engine
            .on_edit(&mut self.volume, &self.channels, &Blocks, &cells);
    }

    fn sky(&self, cell: IVec3) -> u8 {
        self.volume.get(self.channels.sky_light.unwrap(), cell)
    }

    fn lamp(&self, cell: IVec3) -> u8 {
        self.volume.get(self.channels.block_light[0], cell)
    }

    /// The light of all cells from nothing, with what covers them.
    fn check(&self) {
        let mut volume = self.volume.clone();
        let light = self.channels.block_light.iter();
        let light: Vec<_> = light.chain(&self.channels.sky_light).copied().collect();
        let chunks = volume.chunk_coords();
        for c in &chunks {
            for channel in &light {
                volume.chunk_mut(*c).unwrap().fill(*channel, 0);
            }
        }
        let mut engine = LightEngine::new(self.engine.config);
        engine.covered = self.engine.covered.clone();
        engine.light_chunks(&mut volume, &self.channels, &Blocks, &chunks);
        for c in &chunks {
            for channel in &light {
                for i in 0..4096 {
                    let get = |v: &Volume<Cube16>| v.chunk(*c).unwrap().get_index(*channel, i);
                    assert_eq!(get(&self.volume), get(&volume), "chunk {c}, cell {i}");
                }
            }
        }
    }

    fn step(&mut self, ships: &mut [&mut Ship]) -> grid_light::GridLightStats {
        let mut host = VolumeHost::new(&mut self.volume, &mut self.engine, &self.channels, &Blocks);
        let mut grids: Vec<_> = ships.iter_mut().map(|s| s.lit()).collect();
        light_grids(&mut host, GridPlace::default(), &mut grids)
    }
}

struct Ship {
    id: GridId,
    volume: Volume<Cube8>,
    block: ChannelId<u32>,
    light: GridLight<Cube8>,
    place: GridPlace,
}

impl Ship {
    fn new(world: &World, id: u64) -> Self {
        Self {
            id: GridId(id),
            volume: Volume::new(world.schema.clone()),
            block: world.channels.block,
            light: GridLight::new(world.engine.config),
            place: GridPlace::default(),
        }
    }

    /// A box with walls one cell thick, empty inside.
    fn hollow(world: &World, id: u64, size: IVec3) -> Self {
        let mut ship = Self::new(world, id);
        for c in cells(IVec3::ZERO, size) {
            let wall = c.cmpeq(IVec3::ZERO).any() || c.cmpeq(size).any();
            ship.volume.set(ship.block, c, if wall { STONE } else { 0 });
        }
        ship
    }

    fn at(mut self, x: f64, y: f64, z: f64, turn: DQuat) -> Self {
        self.put(x, y, z, turn);
        self
    }

    fn put(&mut self, x: f64, y: f64, z: f64, turn: DQuat) {
        self.place.transform = GridTransform::new(DVec3::new(x, y, z), turn);
    }

    fn lit(&mut self) -> LitGrid<'_, Cube8, u32> {
        LitGrid {
            id: self.id,
            light: &mut self.light,
            volume: &self.volume,
            block: self.block,
            props: &Blocks,
            place: self.place,
        }
    }

    fn level(&self, x: i32, y: i32, z: i32) -> [u8; 4] {
        self.light.level(IVec3::new(x, y, z)).unwrap()
    }

    fn world(&self, cell: IVec3) -> IVec3 {
        let t = self.place.transform;
        let p = (cell.as_dvec3() + 0.5) * self.place.cell_size;
        (t.position + t.rotation * p).floor().as_ivec3()
    }

    /// The same light as worked out from nothing.
    fn check(&mut self, world: &mut World) {
        let mut light = GridLight::new(world.engine.config);
        std::mem::swap(&mut self.light, &mut light);
        let before = world.volume.clone();
        world.step(&mut [self]);
        assert_eq!(world.volume.chunk_coords(), before.chunk_coords());
        for chunk in self.volume.chunk_coords() {
            let (a, b) = (
                light.brick(chunk).unwrap(),
                self.light.brick(chunk).unwrap(),
            );
            for c in cells(IVec3::splat(-1), IVec3::splat(8)) {
                assert_eq!(a.at(c), b.at(c), "chunk {chunk}, cell {c}");
            }
        }
        self.light = light;
    }
}

fn cells(min: IVec3, max: IVec3) -> impl Iterator<Item = IVec3> {
    (min.z..=max.z).flat_map(move |z| {
        (min.y..=max.y).flat_map(move |y| (min.x..=max.x).map(move |x| IVec3::new(x, y, z)))
    })
}

fn turns() -> [DQuat; 5] {
    [
        DQuat::IDENTITY,
        DQuat::from_rotation_y(0.3),
        DQuat::from_rotation_y(std::f64::consts::FRAC_PI_4),
        DQuat::from_rotation_z(0.6) * DQuat::from_rotation_y(1.1),
        DQuat::from_rotation_x(2.2) * DQuat::from_rotation_z(-0.8),
    ]
}

#[test]
fn a_grid_in_line_with_the_world_is_lit_as_its_blocks_would_be() {
    // The same house once as blocks of the world and once as a grid.
    let mut blocks = World::new(3);
    let mut world = World::new(3);
    let at = IVec3::new(-5, 2, -6);
    let mut ship = Ship::new(&world, 9);
    let size = IVec3::new(9, 6, 7);
    let mut build = |c: IVec3, block: u32| {
        ship.volume.set(ship.block, c, block);
        blocks.set(at + c, block);
    };
    for c in cells(IVec3::ZERO, size) {
        if c.cmpeq(IVec3::ZERO).any() || c.cmpeq(size).any() {
            build(c, STONE);
        }
    }
    build(IVec3::new(9, 1, 3), 0);
    build(IVec3::new(9, 2, 3), 0);
    build(IVec3::new(4, 6, 4), RED_GLASS);
    build(IVec3::new(4, 6, 5), WATER);
    build(IVec3::new(1, 3, 2), TORCH);
    build(IVec3::new(10, 1, 2), LAMP);
    let p = at.as_dvec3();
    ship = ship.at(p.x, p.y, p.z, DQuat::IDENTITY);
    world.step(&mut [&mut ship]);
    world.check();
    let light = |w: &World, c: IVec3| {
        let get = |i: usize| w.volume.get(w.channels.block_light[i], c);
        [get(0), get(1), get(2), w.sky(c)]
    };
    for c in cells(at - 4, at + size + 4) {
        assert_eq!(light(&world, c), light(&blocks, c), "in the world at {c}");
    }
    let mut seen = 0;
    for c in cells(IVec3::splat(-1), size + 1) {
        if let Some(level) = ship.light.level(c) {
            assert_eq!(level, light(&blocks, at + c), "in the grid at {c}");
            seen += 1;
        }
    }
    assert!(seen > 700, "{seen}");
}

#[test]
fn closed_rooms_are_dark_and_open_decks_bright_however_a_ship_is_turned() {
    for (i, turn) in turns().into_iter().enumerate() {
        for shift in [0.0, 0.37] {
            let mut world = World::new(1);
            let size = IVec3::new(9, 6, 11);
            let mut ship = Ship::hollow(&world, 5, size).at(shift, 8.0 + shift, shift, turn);
            world.step(&mut [&mut ship]);
            for c in cells(IVec3::ONE, size - 1) {
                assert_eq!(ship.light.level(c).unwrap()[3], 0, "turn {i}, {shift}: {c}");
            }
            // The sides that look up get the sky.
            let up = turn.inverse() * DVec3::Y;
            for axis in 0..3 {
                if up[axis].abs() < 0.5 {
                    continue;
                }
                let deck = if up[axis] > 0.0 { size[axis] + 1 } else { -1 };
                let mut dim = 0;
                let mut all = 0;
                for mut c in cells(IVec3::ZERO, size) {
                    if c[axis] == 0 {
                        c[axis] = deck;
                        all += 1;
                        dim += i32::from(ship.light.level(c).unwrap()[3] < 15);
                    }
                }
                assert!(dim * 20 <= all, "turn {i}, {shift}: {dim} of {all} are dim");
            }
            // It shades the ground.
            let below = ship.place.transform.position + turn * (size.as_dvec3() / 2.0 + 0.5)
                - DVec3::Y * 9.0;
            assert!(world.sky(below.floor().as_ivec3()) < 13);
            world.check();
            ship.check(&mut world);
        }
    }
}

#[test]
fn ships_light_caves_and_each_other_and_take_their_light_along() {
    for turn in turns() {
        let mut world = World::new(1);
        // A closed cave.
        world.fill(IVec3::new(-30, -14, -20), IVec3::new(30, 14, 20), STONE);
        world.fill(IVec3::new(-29, -13, -19), IVec3::new(29, 13, 19), 0);
        assert_eq!(world.sky(IVec3::ZERO), 0);
        let mut lamp = Ship::new(&world, 1).at(0.2, 0.1, 0.3, turn);
        lamp.volume.set(lamp.block, IVec3::ZERO, LAMP);
        let mut plank = Ship::new(&world, 2).at(4.0, 0.0, 0.0, turn);
        for x in 0..6 {
            plank.volume.set(plank.block, IVec3::X * x, STONE);
        }
        world.step(&mut [&mut lamp, &mut plank]);
        let home = lamp.world(IVec3::ZERO);
        assert_eq!(world.lamp(home), 14);
        assert_eq!(world.lamp(home - IVec3::X * 5), 9);
        let next = plank.level(0, 1, 0);
        assert!((7..14).contains(&next[0]) && next[3] == 0, "{next:?}");
        world.check();
        plank.check(&mut world);
        // Far away, both forget it.
        lamp.put(-25.0, 0.0, 0.0, turn);
        world.step(&mut [&mut lamp, &mut plank]);
        assert_eq!(plank.level(0, 1, 0), [0; 4]);
        assert_eq!(world.lamp(home), 0);
        assert!(world.lamp(IVec3::new(-22, 0, 0)) > 7);
        // Gone, it leaves nothing.
        let mut host = VolumeHost::new(
            &mut world.volume,
            &mut world.engine,
            &world.channels,
            &Blocks,
        );
        lamp.light.remove(lamp.id, &mut host);
        plank.light.remove(plank.id, &mut host);
        assert!(world.engine.covered.is_empty());
        for c in cells(IVec3::new(-32, -16, -32), IVec3::new(31, 31, 31)) {
            assert_eq!(world.lamp(c), 0);
        }
        world.check();
    }
}

#[test]
fn a_lamp_in_a_closed_ship_stays_inside() {
    for turn in turns() {
        let mut world = World::new(1);
        let size = IVec3::new(5, 5, 5);
        let mut ship = Ship::hollow(&world, 5, size).at(0.4, 9.2, 0.1, turn);
        for (c, block) in [(1, TORCH), (4, TORCH)] {
            ship.volume.set(ship.block, IVec3::new(c, 1, 1), block);
        }
        world.step(&mut [&mut ship]);
        assert_eq!(ship.level(1, 1, 1)[0], 12);
        let lit = cells(IVec3::new(-20, -10, -20), IVec3::splat(24))
            .filter(|c| world.lamp(*c) > 0)
            .filter(|c| {
                let p = ship.place.cell_at(c.as_dvec3() + 0.5);
                p.cmplt(IVec3::ZERO).any() || p.cmpgt(size).any()
            })
            .count();
        assert_eq!(lit, 0);
    }
}

#[test]
fn moving_and_editing_ends_in_the_same_light_as_starting_there() {
    let mut world = World::new(3);
    world.fill(IVec3::new(-32, -16, -32), IVec3::new(31, -1, 31), STONE);
    world.fill(IVec3::new(-20, 14, -20), IVec3::new(0, 14, 20), STONE);
    world.set(IVec3::new(5, 0, 5), TORCH);
    let mut a = Ship::hollow(&world, 1, IVec3::new(9, 5, 12));
    for y in 1..3 {
        a.volume.set(a.block, IVec3::new(4, y, 0), 0);
    }
    a.volume.set(a.block, IVec3::new(1, 2, 9), TORCH);
    let mut b = Ship::hollow(&world, 2, IVec3::new(3, 3, 3));
    b.place.cell_size = 0.5;
    b.volume.set(b.block, IVec3::new(0, 4, 0), LAMP);
    let mut seed = 7u64;
    let mut random = |n: u64| {
        seed = seed
            .wrapping_mul(0x5851_f42d_4c95_7f2d)
            .wrapping_add(0x1405_7b7e_f767_814f);
        (seed >> 33) % n
    };
    for step in 0..40 {
        let t = f64::from(step);
        let turn = DQuat::from_rotation_y(t * 0.07) * DQuat::from_rotation_z((t * 0.2).sin() * 0.4);
        a.put(-14.0 + t * 0.31, 3.0 + (t * 0.3).sin(), -4.0, turn);
        b.put(6.0 - t * 0.2, 6.0, 1.0, turn.inverse());
        let c = IVec3::from_array([10, 6, 13].map(|n| random(n) as i32));
        a.volume.set(a.block, c, random(7) as u32);
        // Beyond the edges of its chunks, and back.
        a.volume
            .set(a.block, IVec3::new(16, 0, 0), (step / 10 % 2) as u32);
        let c = IVec3::from_array([20, 8, 20].map(|n| random(n) as i32)) - IVec3::new(12, 0, 10);
        world.set(c, random(7) as u32);
        world.step(&mut [&mut a, &mut b]);
        if step % 8 == 7 {
            // Bring them to rest: a moving one may be a little behind.
            world.step(&mut [&mut a, &mut b]);
            world.check();
            a.check(&mut world);
            b.check(&mut world);
        }
    }
}

#[test]
fn only_what_changed_is_worked_out() {
    let mut world = World::new(1);
    world.fill(IVec3::new(-32, -16, -32), IVec3::new(31, -1, 31), STONE);
    let mut near = Ship::hollow(&world, 1, IVec3::new(6, 4, 6)).at(0.0, 4.0, 0.0, turns()[1]);
    let mut far = Ship::hollow(&world, 2, IVec3::new(6, 4, 6)).at(-28.0, 20.0, -28.0, turns()[2]);
    world.step(&mut [&mut near, &mut far]);
    let first = near.light.take_changed();
    assert_eq!(first, near.volume.chunk_coords());
    far.light.take_changed();
    // At rest.
    let still = grid_light::GridLightStats::default();
    assert_eq!(world.step(&mut [&mut near, &mut far]), still);
    // Hardly moved: nothing until it rests there.
    near.place.transform.position.x += 0.05;
    assert_eq!(world.step(&mut [&mut near, &mut far]), still);
    let rest = world.step(&mut [&mut near, &mut far]);
    assert_eq!(rest.grids, 1);
    assert_eq!(world.step(&mut [&mut near, &mut far]), still);
    // Up in the open sky it moves without any cell getting other light.
    far.place.transform.position.x += 1.0;
    let moved = world.step(&mut [&mut near, &mut far]);
    assert!(moved.covered > 0);
    let all = far.volume.chunk_count() * 512;
    assert!(moved.changed * 3 < all, "{moved:?} of {all}");
    near.light.take_changed();
    far.light.take_changed();
    // A torch on the ground only touches the ship beside it.
    world.set(IVec3::new(2, 0, 2), TORCH);
    let torch = world.step(&mut [&mut near, &mut far]);
    assert!(
        torch.grids == 1 && torch.covered == 0 && torch.changed > 10,
        "{torch:?}"
    );
    assert!(!near.light.take_changed().is_empty());
    assert!(far.light.take_changed().is_empty());
}

#[test]
fn half_blocks_stop_light_inside_a_grid_and_bricks_tell_walls_apart() {
    let mut world = World::new(1);
    world.fill(IVec3::new(-32, 20, -32), IVec3::new(31, 20, 31), STONE);
    world.fill(IVec3::new(-32, -16, -32), IVec3::new(31, 19, 31), 0);
    let mut ship = Ship::hollow(&world, 1, IVec3::new(4, 6, 4)).at(0.0, 3.0, 0.0, DQuat::IDENTITY);
    for c in cells(IVec3::new(1, 3, 1), IVec3::new(3, 3, 3)) {
        ship.volume.set(ship.block, c, HALF);
    }
    ship.volume.set(ship.block, IVec3::new(2, 5, 2), TORCH);
    world.step(&mut [&mut ship]);
    assert_eq!(ship.level(2, 3, 2)[0], 10);
    let brick = ship.light.brick(IVec3::ZERO).unwrap();
    let blocked = |x, y, z| brick.at(IVec3::new(x, y, z)) & LightBrick::BLOCKED != 0;
    assert!(blocked(0, 0, 0) && !blocked(1, 1, 1) && !blocked(-1, 0, 0));
    assert_eq!(
        brick.at(IVec3::new(2, 5, 2)),
        LightBrick::pack([12, 12, 12, 0], 15, false)
    );
    let point = ship.place.transform.position + DVec3::new(2.5, 5.5, 2.5);
    assert_eq!(ship.light.light_at(point), Some([12, 12, 12, 0]));
    assert_eq!(ship.light.light_at(point + DVec3::X * 2.0), None);
}
