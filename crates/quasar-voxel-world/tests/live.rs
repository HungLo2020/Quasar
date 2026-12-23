//! The running block world: loading, light, edits and geometry.
#![cfg(feature = "live")]
use quasar_math::{IVec3, Vec3};
use quasar_voxel::{AIR, ChannelId, Chunk, Cube16, Face, Orientation, Schema, VoxelSource};
use quasar_voxel_world::live::{
    BlockSet, ChunkState, EDGE, Fall, MeshUpdate, Viewer, VoxelChanges, VoxelLight, VoxelSetup,
    Voxels, VoxelsConfig,
};
use quasar_voxel_world::sculpt::{Brush, Mode};
use quasar_voxel_world::{LightKind, LightProperties};
use std::collections::BTreeMap;
use std::sync::Arc;

const BLOCKS: &str = r##"
[[block]]
name = "stone"
color = "#888888"
[[block]]
name = "leaves"
color = "#308030"
draw = "cutout"
dims = 1
[[block]]
name = "glass"
color = "#a0c0ff40"
draw = "blend"
[[block]]
name = "lamp"
color = "#ffe0a0"
light = 14
[[block]]
name = "slab"
color = "#666666"
height = 0.5
"##;

fn blocks(colored: bool) -> BlockSet {
    let mut text = BLOCKS.to_owned();
    if colored {
        text += "[[block]]\nname = \"ruby\"\ncolor = \"#ff0000\"\nlight = [12, 3, 0]\n";
    }
    BlockSet::from_toml(&text).unwrap()
}

/// Hills with caves, leaves on top and lamps in the ground.
struct Hills {
    block: ChannelId<u16>,
    ids: [u16; 3],
}

impl VoxelSource<Cube16> for Hills {
    fn generate(&self, schema: &Schema, at: IVec3, _: u32, chunk: &mut Chunk<Cube16>) {
        let [stone, leaves, lamp] = self.ids;
        let mut cells = [AIR; 4096];
        for (i, cell) in cells.iter_mut().enumerate() {
            use quasar_voxel::ChunkLayout;
            let p = at * EDGE + Cube16::local(i).as_ivec3();
            let top = 6 + (p.x.div_euclid(5) * 7 + p.z.div_euclid(3) * 5).rem_euclid(9);
            let cave = (p.x + p.y * 2).rem_euclid(11) < 4 && p.z.rem_euclid(13) < 9;
            *cell = if p.y < top && !cave {
                if (p.x * 31 + p.y * 17 + p.z * 13).rem_euclid(397) == 0 {
                    lamp
                } else {
                    stone
                }
            } else if p.y == top + 3 && (p.x + p.z).rem_euclid(7) < 3 {
                leaves
            } else {
                AIR
            };
        }
        chunk.write_all(schema, self.block, &cells);
    }
}

fn hills(colored: bool, config: VoxelsConfig) -> Voxels {
    hills_of(blocks(colored), config)
}

fn hills_of(blocks: BlockSet, config: VoxelsConfig) -> Voxels {
    hills_with(VoxelSetup::new(blocks), config)
}

fn hills_with(setup: VoxelSetup, config: VoxelsConfig) -> Voxels {
    let id = |name| setup.blocks.find(name).unwrap();
    let source = Hills {
        block: setup.channels.block,
        ids: [id("stone"), id("leaves"), id("lamp")],
    };
    Voxels::new(setup.with_source(source), config)
}

fn config(wait: bool) -> VoxelsConfig {
    VoxelsConfig {
        bottom: -32,
        height: 80,
        loads_per_step: 3,
        wait,
        workers: 3,
        ..VoxelsConfig::default()
    }
}

/// Whether everything around a column is loaded.
fn is_inside(world: &Voxels, (x, z): (i32, i32)) -> bool {
    (0..9).all(|i| world.has_column(x + i % 3 - 1, z + i / 3 - 1))
}

/// Light that came about step by step is that of a world lit at once.
fn check_light(world: &Voxels, when: &str) {
    let reference = world.reference_light();
    let mut channels = world.channels().block_light.clone();
    channels.push(world.channels().sky_light);
    let mut lit = 0;
    for (cx, cz) in world.columns() {
        // Light from next door stays when that is unloaded.
        if !is_inside(world, (cx, cz)) {
            continue;
        }
        for y in world.height() {
            for i in 0..EDGE * EDGE {
                let at = IVec3::new(cx * EDGE + i % EDGE, y, cz * EDGE + i / EDGE);
                for channel in &channels {
                    let level = world.volume().get(*channel, at);
                    assert_eq!(level, reference.get(*channel, at), "{when}: {at}");
                    lit += usize::from(level > 0);
                }
            }
        }
    }
    assert!(lit > 1000 || world.columns().is_empty(), "{when}: {lit}");
}

struct Random(u64);
impl Random {
    fn below(&mut self, n: i32) -> i32 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(99991);
        ((self.0 >> 33) % n as u64) as i32
    }
}

#[test]
fn light_is_right_after_loading_edits_and_moving() {
    for colored in [false, true] {
        let mut world = hills(colored, config(true));
        let names = ["air", "stone", "lamp", "leaves", "glass", "air"];
        let mut random = Random(7);
        for (step, x) in [0.0, 20.0, 50.0, 0.0].into_iter().enumerate() {
            world.set_viewers(&[Viewer::new(Vec3::new(x, 8.0, 0.0), 2)]);
            world.settle();
            check_light(&world, &format!("step {step}, loaded"));
            for _ in 0..60 {
                let at = IVec3::new(
                    x as i32 + random.below(40) - 20,
                    random.below(30) - 8,
                    random.below(40) - 20,
                );
                world.set(at, names[random.below(6) as usize]).unwrap();
            }
            let a = IVec3::new(x as i32, 12, -4);
            let filled = world.fill(a, a + IVec3::new(6, 2, 7), "stone").unwrap();
            assert!(filled > 0 || step == 3, "back at the start");
            check_light(&world, &format!("step {step}, edited"));
        }
    }
}

/// The rules of the block set, and light doesn't get through the bottom of a
/// slab.
struct ShutSlabs(BlockSet);

impl VoxelLight for ShutSlabs {
    fn cost(&self, block: u16, light: LightKind, fall: Fall) -> Option<u8> {
        self.0.cost(block, light, fall)
    }
    fn emission(&self, block: u16, channel: usize) -> u8 {
        self.0.emission(block, channel)
    }
    fn blocks_face(&self, block: u16, face: Face) -> bool {
        self.0.name(block) == "slab" && face == Face::NegY
    }
}

fn shut_slabs() -> VoxelSetup {
    VoxelSetup::new(blocks(false)).with_light(ShutSlabs(blocks(false)))
}

#[test]
fn light_stops_at_the_shut_side_of_a_block() {
    let mut world = hills_with(shut_slabs(), config(true));
    let mut random = Random(3);
    for x in [0.0, 30.0, 0.0] {
        world.set_viewers(&[Viewer::new(Vec3::new(x, 8.0, 0.0), 2)]);
        world.settle();
        check_light(&world, "loaded");
        for i in 0..150 {
            let mut below = |n| random.below(n);
            let at = IVec3::new(x as i32 + below(40) - 20, below(56) - 8, below(40) - 20);
            world
                .set(at, ["slab", "slab", "lamp", "air"][i % 4])
                .unwrap();
        }
        check_light(&world, "edited");
    }
    // A roof of slabs: the sky is on them, and what is below is in shade.
    let roof = IVec3::new(-4, 40, -4);
    world
        .fill(roof - IVec3::Y * 4, roof + IVec3::new(8, 4, 8), "air")
        .unwrap();
    world
        .fill(roof, roof + IVec3::new(8, 0, 8), "slab")
        .unwrap();
    let middle = roof + IVec3::new(4, 0, 4);
    assert_eq!(world.light(middle).sky, 15);
    assert_eq!(world.light(middle - IVec3::Y).sky, 10);
    check_light(&world, "under a roof");
    // A lamp on it shines around its edge only.
    world.set(middle + IVec3::Y, "lamp").unwrap();
    assert_eq!(world.light(middle).block, 13);
    assert!(world.light(middle - IVec3::Y).block < 8);
    check_light(&world, "with a lamp");
}

#[test]
fn a_ship_knows_the_shut_sides_of_its_blocks() {
    let ship = Voxels::new(
        shut_slabs(),
        VoxelsConfig {
            whole: true,
            ..config(true)
        },
    );
    let slab = u32::from(ship.blocks().find("slab").unwrap());
    let shut = |face| LightProperties::blocks_face(&ship, slab, face);
    assert!(ship.has_face_blocking() && shut(Face::NegY) && !shut(Face::PosY));
    assert!(!whole().has_face_blocking());
}

#[test]
fn loading_in_the_background_ends_the_same() {
    let mut now = hills(false, config(true));
    let mut later = hills(false, config(false));
    let path = [0.0, 33.0, 70.0, 40.0];
    for x in path {
        let viewers = [Viewer::new(Vec3::new(x, 0.0, 5.0), 3)];
        now.set_viewers(&viewers);
        now.settle();
        later.set_viewers(&viewers);
        // Not waiting for all of it, as in a game.
        for _ in 0..5 {
            later.load();
        }
        // An edit where nothing is loaded yet stays.
        let at = IVec3::new(x as i32 + 40, 20, 5);
        for world in [&mut now, &mut later] {
            world.set(at, "lamp").unwrap();
        }
    }
    let far = IVec3::new(2000, 0, 0);
    assert_eq!(later.chunk_state(far), ChunkState::NotLoaded);
    while !later.is_settled() {
        later.load();
        std::thread::yield_now();
    }
    // Which columns are kept a bit past the edge depends on the way there.
    let both: Vec<_> = now
        .columns()
        .into_iter()
        .filter(|c| is_inside(&now, *c) && is_inside(&later, *c))
        .collect();
    assert!(both.len() > 10);
    for (cx, cz) in both {
        for y in now.height() {
            for i in 0..EDGE * EDGE {
                let at = IVec3::new(cx * EDGE + i % EDGE, y, cz * EDGE + i / EDGE);
                assert_eq!(now.block(at), later.block(at), "{at}");
                assert_eq!(now.light(at), later.light(at), "{at}");
            }
        }
    }
    check_light(&later, "background");
}

#[test]
fn unloading_keeps_what_was_built() {
    let mut world = hills(false, config(true));
    world.set_viewers(&[Viewer::new(Vec3::ZERO, 2)]);
    world.settle();
    let at = IVec3::new(3, 25, 3);
    world.set(at, "lamp").unwrap();
    world.set_viewers(&[Viewer::new(Vec3::X * 500.0, 2)]);
    world.settle();
    assert!(!world.is_loaded(at));
    // Only the edited chunk of the old place is left.
    let stats = world.stats();
    assert_eq!(stats.chunks, stats.columns * world.layers().len() + 1);
    // Changed while nobody was there.
    world.set(at + IVec3::Y, "lamp").unwrap();
    world.set(at, "air").unwrap();
    world.set_viewers(&[Viewer::new(Vec3::ZERO, 2)]);
    world.settle();
    assert_eq!(world.name(at + IVec3::Y), "lamp");
    assert_eq!(world.light(at).block, 13);
    check_light(&world, "back again");

    // A lamp in an unloaded column that shines into a loaded one, and is
    // gone when the column comes back.
    let at = IVec3::new(16, 26, 0);
    world.set(at, "lamp").unwrap();
    let mut viewer = Viewer::new(Vec3::X * -40.0, 3);
    viewer.keep_margin = 0;
    world.set_viewers(&[viewer]);
    world.settle();
    assert!(world.is_loaded(at - IVec3::X) && !world.is_loaded(at));
    assert_eq!(world.light(at - IVec3::X).block, 13);
    world.set(at, "air").unwrap();
    viewer.position.x = 0.0;
    world.set_viewers(&[viewer]);
    world.settle();
    check_light(&world, "without the lamp");
    world.set_viewers(&[]);
    world.settle();
    assert_eq!(world.stats().columns, 0);
}

#[test]
fn readers_get_the_geometry_and_every_change() {
    let mut world = hills(false, config(true));
    world.set_viewers(&[Viewer::new(Vec3::ZERO, 3)]);
    world.settle();
    assert_eq!(world.stats().meshes_built, 0, "nobody looks");

    let reader = world.feed().subscribe();
    assert!(reader.is_waiting());
    world.settle();
    let mut shown = BTreeMap::new();
    let mut take = |world: &Voxels, reader: &quasar_voxel_world::live::MeshReader| {
        let updates = reader.take();
        for (chunk, update) in &updates {
            match update {
                MeshUpdate::Show { mesh, .. } => {
                    assert!(world.draws_column(chunk.x, chunk.z));
                    shown.insert(chunk.to_array(), mesh.clone());
                }
                MeshUpdate::Remove => {
                    shown.remove(&chunk.to_array());
                }
            }
        }
        (updates.len(), shown.clone())
    };
    let (_, first) = take(&world, &reader);
    assert!(!reader.is_waiting());
    let quads = |shown: &BTreeMap<[i32; 3], Option<Arc<_>>>| -> usize {
        shown
            .values()
            .flatten()
            .map(|m: &Arc<quasar_voxel_mesh::MeshBuffers>| m.quad_count())
            .sum()
    };
    assert_eq!(quads(&first), world.stats().quads);
    assert!(quads(&first) > 1000);

    // One block in the open: its chunk, not the whole world.
    world.set(IVec3::new(8, 30, 8), "stone").unwrap();
    world.mesh(Vec3::ZERO);
    let (count, second) = take(&world, &reader);
    assert_eq!(quads(&second), quads(&first) + 6);
    assert!((1..=27).contains(&count), "{count}");

    // A second reader gets everything too.
    let other = world.feed().subscribe();
    world.settle();
    assert_eq!(other.take().len(), second.len());
    drop((reader, other));

    world.set_viewers(&[]);
    world.settle();
    assert_eq!(world.stats().meshed, 0);
}

#[test]
fn structures_copy_and_stamp() {
    let mut world = Voxels::new(VoxelSetup::new(blocks(false)), config(true));
    world.set_viewers(&[Viewer::new(Vec3::ZERO, 2)]);
    world.settle();
    assert_eq!(world.light(IVec3::new(0, -32, 0)).sky, 15, "an empty world");
    world
        .fill(IVec3::ZERO, IVec3::new(2, 0, 2), "stone")
        .unwrap();
    world.set(IVec3::Y, "lamp").unwrap();
    let house = world
        .copy("house", IVec3::new(2, 1, 2), IVec3::ZERO)
        .unwrap();
    assert_eq!(house.len(), 10);
    let at = IVec3::new(-10, 5, 7);
    assert_eq!(world.stamp(&house, at), Ok(10));
    assert_eq!(world.name(at + IVec3::Y), "lamp");
    assert_eq!(world.copy("house", at, at + IVec3::new(2, 1, 2)), Ok(house));
    check_light(&world, "stamped");

    assert!(world.set(at, "cheese").unwrap_err().contains("cheese"));
    assert!(world.set(IVec3::Y * 1000, "stone").is_err());
    // What sticks out of the world is cut off.
    let top = world.height().end;
    let cells = world.fill(
        IVec3::new(0, top - 2, 0),
        IVec3::new(0, top + 5, 0),
        "stone",
    );
    assert_eq!(cells, Ok(2));
}

#[test]
fn placing_and_bumping() {
    let mut world = Voxels::new(VoxelSetup::new(blocks(false)), config(true));
    world.set_viewers(&[Viewer::new(Vec3::ZERO, 2)]);
    world.settle();
    let slab = world.blocks().find("slab").unwrap();
    let at = IVec3::new(1, 2, 3);
    world.place(at, slab, Orientation(0)).unwrap();
    assert!(world.place(at, slab, Orientation(0)).is_err(), "taken");
    let feet = at.as_vec3() + Vec3::new(0.3, 0.0, 0.3);
    let blocked = |world: &Voxels, up: f32| {
        let min = feet + Vec3::Y * up;
        world.is_blocked(min, min + Vec3::new(0.4, 1.0, 0.4))
    };
    assert!(blocked(&world, 0.4));
    assert!(!blocked(&world, 0.5));
    let hit = world.raycast(feet + Vec3::Y * 5.0, -Vec3::Y, 9.0, |_| true);
    assert_eq!(hit.unwrap().voxel, at);
    // On its side it takes up the other half.
    world.remove(at).unwrap();
    let turned = Orientation::all()
        .find(|o| o.rotate(IVec3::Y) == IVec3::X)
        .unwrap();
    world.place(at, slab, turned).unwrap();
    let [min, max] = world.solid_boxes(at).next().unwrap();
    assert!((max - min).abs_diff_eq(Vec3::new(0.5, 1.0, 1.0), 1e-5));
    assert_eq!(world.remove(at), Some(slab));
    assert!(!blocked(&world, 0.0));
    assert!(world.is_blocked(Vec3::X * 900.0, Vec3::X * 900.0 + 1.0));
}

#[test]
fn changes_go_into_a_file_and_back() {
    let mut world = hills(false, config(true));
    world.set_viewers(&[Viewer::new(Vec3::ZERO, 2)]);
    world.settle();
    assert!(world.changes().is_empty());
    let a = IVec3::new(-20, 10, -3);
    world.fill(a, a + IVec3::new(30, 4, 5), "glass").unwrap();
    world.fill(a - 9, a - 6, "air").unwrap();
    let slab = world.blocks().find("slab").unwrap();
    let turn = Orientation(5);
    world.place(IVec3::new(0, 40, 0), slab, turn).unwrap();
    let text = world.changes().to_json();
    assert!(text.lines().count() < 60, "{text}");

    let changes = quasar_voxel_world::live::VoxelChanges::from_json(&text).unwrap();
    assert_eq!(changes, world.changes());
    let mut again = hills(false, config(true));
    // Before anything is loaded, as when a game starts.
    again.apply_changes(&changes).unwrap();
    again.set_viewers(&[Viewer::new(Vec3::ZERO, 2)]);
    again.settle();
    for (cx, cz) in world.columns() {
        for y in world.height() {
            for i in 0..EDGE * EDGE {
                let at = IVec3::new(cx * EDGE + i % EDGE, y, cz * EDGE + i / EDGE);
                assert_eq!(world.block(at), again.block(at), "{at}");
                assert_eq!(world.orientation(at), again.orientation(at), "{at}");
            }
        }
    }
    check_light(&again, "from a file");
    assert_eq!(again.changes().to_json(), text);

    let wrong = text.replace("glass", "cheese");
    let wrong = quasar_voxel_world::live::VoxelChanges::from_json(&wrong).unwrap();
    assert!(again.apply_changes(&wrong).unwrap_err().contains("cheese"));
}

/// Every kind of edit, near the viewer and far from it, can be taken back,
/// and made again with the same result.
#[test]
fn edits_are_undone_and_redone() {
    let mut set = blocks(false);
    let door = quasar_voxel::BlockDef::cube("door", 0).with_footprint(vec![
        IVec3::ZERO,
        IVec3::Y,
        IVec3::Y * 2,
    ]);
    set.catalog.add(door);
    let mut world = hills_of(set, config(true));
    world.set_viewers(&[Viewer::new(Vec3::new(8.0, 8.0, 8.0), 2)]);
    world.load_all();
    let door = world.blocks().find("door").unwrap();
    let turn = Orientation(7);
    world
        .place(IVec3::new(5, 17, 5), door, Orientation(0))
        .unwrap();

    let brush = |mode, radius| Brush {
        mode,
        radius,
        ..Brush::default()
    };
    let hut = world
        .copy("part", IVec3::new(0, 0, 0), IVec3::new(9, 20, 9))
        .unwrap();
    assert_eq!(
        hut.cells().filter(|c| c.1 == "door").count(),
        1,
        "once, not thrice"
    );
    type Edit<'a> = Box<dyn Fn(&mut Voxels) -> Result<usize, String> + 'a>;
    let edits: Vec<Edit> = vec![
        Box::new(|v| v.fill(IVec3::new(-3, 2, 4), IVec3::new(6, 18, 20), "glass")),
        Box::new(|v| v.fill(IVec3::new(300, -9, 0), IVec3::new(331, 9, 3), "lamp")),
        Box::new(|v| v.set(IVec3::new(500, 0, 500), "air").map(usize::from)),
        Box::new(|v| v.sculpt(&brush(Mode::Remove, 5.0), &[Vec3::new(9.0, 6.0, 2.0)], None)),
        Box::new(|v| {
            let path = [Vec3::new(0.0, 14.0, 0.0), Vec3::new(4.0, 15.0, 2.0)];
            v.sculpt(&brush(Mode::Add, 3.0), &path, Some("leaves"))
        }),
        Box::new(|v| {
            v.sculpt(
                &brush(Mode::Paint, 7.0),
                &[Vec3::new(-200.5, 4.0, 9.0)],
                Some("slab"),
            )
        }),
        Box::new(|v| v.sculpt(&brush(Mode::Smooth, 6.0), &[Vec3::new(2.0, 9.0, 2.0)], None)),
        Box::new(|v| Ok(v.restore(IVec3::new(-3, -99, 0), IVec3::new(4, 99, 11)))),
        Box::new(|v| v.stamp(&hut.turned(1), IVec3::new(-12, 12, -3))),
        Box::new(move |v| {
            v.place(IVec3::new(-40, 25, 7), door, turn)
                .map_err(|e| format!("{e:?}"))?;
            Ok(1)
        }),
    ];
    let mut states = vec![world.changes()];
    let mut undos = Vec::new();
    for (i, edit) in edits.iter().enumerate() {
        let (changed, undo) = world.record(edit);
        assert!(changed.unwrap() > 0, "edit {i}");
        // It survives being written down.
        undos.push(VoxelChanges::from_json(&undo.to_json()).unwrap());
        states.push(world.changes());
        assert_ne!(states[i], states[i + 1], "edit {i}");
        check_light(&world, "after an edit");
    }
    world.forget_strays();
    // The doors that were cut into are gone as a whole.
    let part = world.channels().part;
    assert!((14..22).all(|y| world.volume().get(part, IVec3::new(5, y, 5)) == 0));
    for i in (0..edits.len()).rev() {
        let ((), again) = world.record(|v| v.apply_changes(&undos[i]).unwrap());
        assert_eq!(world.changes(), states[i], "undoing edit {i}");
        // Undoing can itself be undone.
        world.apply_changes(&again).unwrap();
        assert_eq!(world.changes(), states[i + 1], "redoing edit {i}");
        world.apply_changes(&undos[i]).unwrap();
    }
    check_light(&world, "after undoing everything");
    world
        .sculpt(&brush(Mode::Remove, 9.0), &[Vec3::ZERO], None)
        .unwrap();
    world.restore(IVec3::splat(-99), IVec3::splat(99));
    assert!(world.changes().is_empty());
    // The turned door came along with the copy.
    let mut other = hills_of(world.blocks().as_ref().clone(), config(true));
    other.stamp(&hut.turned(1), IVec3::new(0, 24, 0)).unwrap();
    let doors = (0..12 * 24 * 12)
        .filter(|i| other.block(IVec3::new(i % 12, 24 + i / 144, i / 12 % 12)) == door);
    assert_eq!(doors.count(), 3);
}

fn whole() -> Voxels {
    let config = VoxelsConfig {
        whole: true,
        wait: true,
        workers: 2,
        ..VoxelsConfig::default()
    };
    Voxels::new(VoxelSetup::new(blocks(false)), config)
}

#[test]
fn a_whole_grid_is_all_there_at_any_height() {
    let mut ship = whole();
    assert!(ship.is_whole() && ship.bounds().is_none());
    // Far above and below what a streamed world could hold.
    let (low, high) = (IVec3::new(-3, -5000, 2), IVec3::new(2, 9000, 4));
    ship.set(low, "stone").unwrap();
    ship.set(high, "slab").unwrap();
    assert_eq!((ship.name(low), ship.name(high)), ("stone", "slab"));
    let (from, to) = ship.bounds().unwrap();
    assert!(from.cmple(low).all() && to.cmpge(high).all());
    assert!(ship.is_loaded(IVec3::splat(1000)) && ship.is_settled());
    // Nobody has to look for it to be drawn.
    let reader = ship.feed().subscribe();
    ship.mesh_all(Vec3::ZERO);
    let shown = reader
        .take()
        .into_iter()
        .filter(|(_, update)| match update {
            MeshUpdate::Show { mesh, .. } => mesh.is_some(),
            MeshUpdate::Remove => false,
        });
    let shown: Vec<IVec3> = shown.map(|(chunk, _)| chunk).collect();
    assert_eq!(shown.len(), 2, "{shown:?}");
    ship.set(low, "air").unwrap();
    assert_eq!(ship.bounds().unwrap().0.y, high.y.div_euclid(EDGE) * EDGE);
}

#[test]
fn light_in_a_whole_grid_crosses_its_chunks() {
    let mut ship = whole();
    // A lamp at the very corner of a chunk, with nothing beside it.
    ship.set(IVec3::splat(EDGE - 1), "lamp").unwrap();
    for (steps, side) in [
        (1, IVec3::X),
        (5, IVec3::Y),
        (9, IVec3::Z),
        (3, IVec3::NEG_X),
    ] {
        let light = ship.light(IVec3::splat(EDGE - 1) + side * steps);
        assert_eq!(i32::from(light.block), 14 - steps, "{side}");
    }
    let reference = ship.reference_light();
    let channel = ship.channels().block_light[0];
    for x in 0..EDGE * 2 {
        for y in 0..EDGE * 2 {
            let at = IVec3::new(x, y, EDGE);
            let level = ship.volume().get(channel, at);
            assert_eq!(level, reference.get(channel, at), "{at}");
        }
    }
    ship.set(IVec3::splat(EDGE - 1), "air").unwrap();
    assert_eq!(ship.light(IVec3::splat(EDGE)).block, 0);
}

#[test]
fn pieces_take_everything_of_their_cells_along() {
    let mut ship = whole();
    // Two halves over a chunk's edge, held together by one block.
    ship.fill(IVec3::new(0, 0, 0), IVec3::new(9, 2, 2), "stone")
        .unwrap();
    ship.fill(IVec3::new(11, 0, 0), IVec3::new(24, 2, 2), "stone")
        .unwrap();
    ship.set(IVec3::new(10, 1, 1), "stone").unwrap();
    ship.set(IVec3::new(4, 3, 1), "lamp").unwrap();
    assert!(ship.split().is_empty());
    let before = ship.copy("all", IVec3::ZERO, IVec3::new(9, 3, 2)).unwrap();
    ship.remove(IVec3::new(10, 1, 1)).unwrap();
    assert!(ship.is_cut());
    let mut pieces = ship.split();
    assert!(!ship.is_cut() && pieces.len() == 1);
    let piece = &mut pieces[0];
    // The smaller part went, with its lamp and its light.
    let after = piece.copy("all", IVec3::ZERO, IVec3::new(9, 3, 2)).unwrap();
    assert_eq!(before, after);
    assert_eq!(piece.light(IVec3::new(4, 5, 1)).block, 12);
    assert_eq!(ship.light(IVec3::new(4, 5, 1)).block, 0);
    assert_eq!(ship.name(IVec3::new(0, 0, 0)), "air");
    assert_eq!(ship.name(IVec3::new(11, 0, 0)), "stone");
    // It can come apart again, all by itself.
    piece
        .fill(IVec3::new(4, 0, 0), IVec3::new(4, 3, 2), "air")
        .unwrap();
    assert_eq!(piece.split().len(), 1);
}

fn by_hand() -> VoxelsConfig {
    VoxelsConfig {
        by_hand: true,
        ..config(true)
    }
}

/// The chunks of a column as a game would have them.
fn column_of(world: &Voxels, (x, z): (i32, i32)) -> Vec<(i32, Chunk<Cube16>)> {
    let chunk = |y| world.volume().chunk(IVec3::new(x, y, z)).cloned();
    let layers = world.layers();
    layers.map(|y| (y, chunk(y).unwrap())).collect()
}

#[test]
fn a_game_puts_columns_in_and_takes_them_out() {
    let mut from = hills(true, config(true));
    from.set_viewers(&[Viewer::new(Vec3::new(8.0, 0.0, 8.0), 3)]);
    from.settle();
    let mut world = hills(true, by_hand());
    assert!(world.is_missing(0, 0) && world.is_settled());
    let columns: Vec<_> = (0..25)
        .map(|i| (i * 7 % 25 / 5 - 2, i * 7 % 5 - 2))
        .collect();
    for at in &columns {
        world
            .insert_column(at.0, at.1, column_of(&from, *at))
            .unwrap();
    }
    check_light(&world, "put in");
    let here = IVec3::new(3, 9, 5);
    assert_eq!(world.block(here), from.block(here));
    assert!(world.take_edited().is_empty() && world.changes().is_empty());

    // A lamp that shines over the edge, and is gone when it comes back.
    let at = IVec3::new(16, 26, 4);
    let seen = world.version();
    world.set(at, "lamp").unwrap();
    assert_eq!(world.changed_since(seen).unwrap().count(), 1);
    assert_eq!(world.light(at - IVec3::X).block, 13);
    let taken = world.remove_column(1, 0);
    let edited: Vec<i32> = taken
        .iter()
        .filter(|c| c.1.is_edited())
        .map(|c| c.0)
        .collect();
    assert_eq!(edited, [at.y.div_euclid(EDGE)]);
    assert!(!world.is_loaded(at) && world.take_edited().is_empty());
    assert_eq!(
        world.changed_since(seen).unwrap().count(),
        world.layers().len()
    );
    world.insert_column(1, 0, column_of(&from, (1, 0))).unwrap();
    check_light(&world, "without the lamp");
    // Another one takes its place without taking it out first.
    world.insert_column(1, 0, taken).unwrap();
    assert_eq!(world.name(at), "lamp");
    check_light(&world, "with the lamp");
    world.insert_column(1, 0, []).unwrap();
    assert_eq!(world.name(at), "air");
    check_light(&world, "nothing there");

    // What isn't loaded can't be changed, and nobody loads it.
    let out = IVec3::new(16 * 9, 5, 0);
    assert_eq!(world.set(out, "stone"), Ok(false));
    assert_eq!(world.set_block(out, 1), Ok(None));
    assert!(world.place(out, 1, Orientation::IDENTITY).is_err());
    let half = world.fill(IVec3::new(47, 40, 0), IVec3::new(48, 40, 0), "stone");
    assert_eq!(half, Ok(1));
    world.set_viewers(&[Viewer::new(Vec3::X * 500.0, 2)]);
    world.settle();
    world.forget_strays();
    assert_eq!(world.columns().len(), 25);
    assert_eq!(world.stats().chunks, 25 * world.layers().len());
    assert!(
        world
            .insert_column(0, 0, [(99, taken_chunk(&from))])
            .is_err()
    );
    assert!(from.insert_column(0, 0, []).is_err());
    assert!(from.remove_column(0, 0).is_empty() && from.has_column(0, 0));
    for (x, z) in columns {
        assert_eq!(world.remove_column(x, z).len(), world.layers().len());
    }
    assert_eq!(world.stats().chunks, 0);
}

fn taken_chunk(from: &Voxels) -> Chunk<Cube16> {
    from.volume().chunk(IVec3::ZERO).unwrap().clone()
}

#[test]
fn readers_see_columns_that_a_game_puts_in() {
    let from = {
        let mut from = hills(false, config(true));
        from.set_viewers(&[Viewer::new(Vec3::ZERO, 3)]);
        from.settle();
        from
    };
    let mut world = hills(false, by_hand());
    let reader = world.feed().subscribe();
    for (x, z) in [(0, 0), (1, 0), (-1, 0), (0, 1), (0, -1)] {
        world.insert_column(x, z, column_of(&from, (x, z))).unwrap();
    }
    world.settle();
    let shown = |updates: &[(IVec3, MeshUpdate)]| {
        let shows =
            |u: &&(IVec3, MeshUpdate)| matches!(&u.1, MeshUpdate::Show { mesh: Some(_), .. });
        updates.iter().filter(shows).count()
    };
    let first = reader.take();
    assert!(shown(&first) > 0);
    world.remove_column(0, 0);
    let gone = reader.take();
    assert!(
        gone.iter()
            .all(|(c, u)| (c.x, c.z) == (0, 0) && matches!(u, MeshUpdate::Remove))
    );
    assert_eq!(gone.len(), world.layers().len());
}

#[test]
fn a_game_lights_a_world_itself() {
    let config = VoxelsConfig {
        own_light: true,
        ..by_hand()
    };
    let mut world = Voxels::new(VoxelSetup::new(blocks(false)), config);
    let schema = world.volume().schema().clone();
    let (block, sky) = (world.channels().block_light[0], world.channels().sky_light);
    let mut chunk = Chunk::new(&schema);
    chunk.write_all(&schema, world.channels().block, &[1u16; 4096]);
    chunk.write_all(&schema, sky, &[9u8; 4096]);
    world.insert_column(0, 0, [(1, chunk)]).unwrap();
    for (x, z) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
        world.insert_column(x, z, []).unwrap();
    }
    // Nobody else puts light in or takes it out.
    let at = IVec3::new(4, 20, 4);
    assert_eq!((world.light(at).sky, world.light(at + EDGE).sky), (9, 0));
    world.set(at, "lamp").unwrap();
    assert_eq!((world.light(at).sky, world.light(at).block), (9, 0));

    let reader = world.feed().subscribe();
    world.settle();
    reader.take();
    let version = world.version();
    world.take_edited();
    let mut batch = quasar_voxel::EditBatch::new();
    batch.set(block, at, 14u8);
    let (_, undo) = world.record(|w| w.edit(&batch));
    assert_eq!(world.light(at).block, 14);
    assert!(world.write_light(IVec3::Y, sky, &[3; 4096]));
    assert!(!world.write_light(IVec3::new(5, 1, 0), sky, &[3; 4096]));
    assert_eq!(world.light(at).sky, 3);
    // It is drawn, but the blocks are what they were.
    world.settle();
    assert!(reader.take().iter().any(|(c, _)| *c == IVec3::Y));
    assert_eq!(world.version(), version);
    assert!(undo.is_empty() && world.take_edited().is_empty());
}

#[test]
fn stairs_are_two_boxes() {
    let stair = "[[block]]\nname = \"stair\"\ncolor = \"#888888\"\n\
        boxes = [[[0, 0, 0], [1, 0.5, 1]], [[0.5, 0.5, 0], [1, 1, 1]]]\n";
    let set = BlockSet::from_toml(&(BLOCKS.to_owned() + stair)).unwrap();
    let id = set.find("stair").unwrap();
    let def = set.catalog.get(id).unwrap();
    assert!(def.is_partial() && !def.opaque && !def.full_cube);
    let mut world = Voxels::new(VoxelSetup::new(set), config(true));
    let reader = world.feed().subscribe();
    world.set_viewers(&[Viewer::new(Vec3::ZERO, 2)]);
    world.settle();
    reader.take();
    let at = IVec3::new(3, 2, 3);
    assert_eq!(world.set_block(at, id), Ok(Some(0)));
    assert_eq!(world.set_block(at, id), Ok(Some(id)));
    assert!(world.set_block(at, 999).is_err());
    let blocked = |world: &Voxels, x: f32, y: f32| {
        let min = at.as_vec3() + Vec3::new(x, y, 0.4);
        world.is_blocked(min, min + 0.2)
    };
    let low = [blocked(&world, 0.1, 0.1), blocked(&world, 0.1, 0.6)];
    assert_eq!((low, blocked(&world, 0.7, 0.6)), ([true, false], true));
    // Both boxes are drawn, with 6 sides each.
    world.settle();
    assert_eq!(world.stats().quads, 12);
    // Stone hides the sides that lie on it: the bottom one, and the high one.
    world.set(at - IVec3::Y, "stone").unwrap();
    world.set(at + IVec3::X, "stone").unwrap();
    world.settle();
    assert_eq!(world.stats().quads, 12 - 3 + 2 * 6 - 2);

    // Turned to the other side, it goes up to the west.
    world.remove(at).unwrap();
    let half =
        |o: &Orientation| (o.rotate(IVec3::X), o.rotate(IVec3::Y)) == (IVec3::NEG_X, IVec3::Y);
    let turn = Orientation::all().find(half).unwrap();
    world.place(at, id, turn).unwrap();
    assert!(blocked(&world, 0.1, 0.6) && !blocked(&world, 0.7, 0.6));
}

#[test]
fn a_mesher_that_panics_costs_only_its_chunk() {
    use quasar_voxel_mesh::MeshBuffers;
    use quasar_voxel_world::live::{BlockMesher, MeshInput, VoxelMesher};
    struct Broken;
    impl VoxelMesher for Broken {
        fn mesh(&self, blocks: &BlockSet, input: &MeshInput, out: &mut MeshBuffers) {
            assert_ne!(input.chunk, IVec3::ZERO, "a mesher's mistake");
            BlockMesher.mesh(blocks, input, out);
        }
    }
    let setup = VoxelSetup::new(blocks(false)).with_mesher(Broken);
    let mut world = hills_with(setup, config(false));
    world.set_viewers(&[Viewer::new(Vec3::new(8.0, 20.0, 8.0), 2)]);
    let reader = world.feed().subscribe();
    world.settle();
    let mut shown = BTreeMap::new();
    for (at, update) in reader.take() {
        if let MeshUpdate::Show { mesh, .. } = update {
            shown.insert(at.to_array(), mesh.is_some());
        }
    }
    assert_eq!(shown.get(&[0, 0, 0]), Some(&false));
    assert_eq!(shown.get(&[1, 0, 0]), Some(&true));
}

/// [`blocks`] with a door, two cells high, and its number.
fn blocks_with_door() -> (BlockSet, u16) {
    let mut blocks = blocks(false);
    let door = quasar_voxel::BlockDef::cube("door", 1).with_footprint(vec![IVec3::ZERO, IVec3::Y]);
    let door = blocks.catalog.add(door);
    (blocks, door)
}

#[test]
fn restoring_half_a_door_takes_out_all_of_it() {
    let (blocks, door) = blocks_with_door();
    let mut world = hills_of(blocks, config(true));
    // Its upper half is in another chunk.
    let low = IVec3::new(3, 31, 3);
    world.place(low, door, Orientation::IDENTITY).unwrap();
    assert_eq!(world.restore(low, low), 2);
    assert_eq!(world.name(low + IVec3::Y), "air");
    assert_eq!(world.remove(low + IVec3::Y), None);
    assert!(world.changes().is_empty());
}

#[test]
fn terrain_nobody_loaded_is_there_to_place_and_remove() {
    let at = IVec3::new(400, -20, 400);
    let mut known = hills(false, config(true));
    known.load_box(at, at + 15);
    let solid = (0..16)
        .map(|x| at + IVec3::X * x)
        .find(|c| known.name(*c) == "stone")
        .unwrap();
    let mut world = hills(false, config(true));
    let lamp = world.blocks().find("lamp").unwrap();
    assert!(world.place(solid, lamp, Orientation::IDENTITY).is_err());
    let mut world = hills(false, config(true));
    assert_eq!(world.remove(solid), world.blocks().find("stone"));
}

#[test]
fn a_brush_makes_no_chunks_above_the_world() {
    let mut setup = VoxelSetup::new(blocks(false));
    let dense = quasar_voxel::StorageKind::Dense;
    let density = setup.schema.channel("density", dense, (-127i8) as u8);
    let mut world = Voxels::new(setup, config(true));
    let top = world.height().end;
    let mut batch = quasar_voxel::EditBatch::new();
    batch
        .ops
        .push(quasar_voxel::EditOp::Brush(quasar_voxel::Brush {
            shape: quasar_voxel::BrushShape::Sphere {
                center: Vec3::new(8.0, top as f32, 8.0),
                radius: 5.0,
            },
            op: quasar_voxel::BrushOp::Add,
            density: density.index() as u16,
            material: None,
        }));
    assert!(world.edit(&batch).changed > 0);
    assert!(world.volume().contains(IVec3::new(0, top / EDGE - 1, 0)));
    assert!(!world.volume().contains(IVec3::new(0, top / EDGE, 0)));
}

#[test]
fn cells_split_off_do_not_hide_what_is_loose() {
    let mut ship = whole();
    ship.fill(IVec3::ZERO, IVec3::new(9, 0, 0), "stone")
        .unwrap();
    ship.split();
    ship.set(IVec3::new(7, 0, 0), "air").unwrap();
    ship.split_off(&[IVec3::ZERO]);
    let pieces = ship.split();
    assert_eq!(pieces.len(), 1);
    assert_eq!(pieces[0].name(IVec3::new(9, 0, 0)), "stone");
    assert!(!ship.is_cut());
}

#[test]
fn a_small_job_queue_only_makes_loading_slower() {
    let pool = quasar_jobs::JobPool::new(quasar_jobs::JobPoolConfig::new(1, 2)).unwrap();
    let mut setup = VoxelSetup::new(blocks(false));
    setup.pool = Some(Arc::new(pool));
    let mut world = hills_with(setup, config(false));
    world.set_viewers(&[Viewer::new(Vec3::ZERO, 1)]);
    let started = std::time::Instant::now();
    while !world.is_settled() {
        world.load();
        assert!(started.elapsed().as_secs() < 60, "it never ends");
    }
    assert!(world.has_column(0, 0));
}

#[test]
fn changes_with_mistakes_change_nothing() {
    let mut world = hills(false, config(true));
    let max = i32::MAX;
    for (channel, corner, value) in [
        ("orientation", 0, 300),
        ("orientation", 0, 24),
        ("part", max, 1),
    ] {
        let mut changes = VoxelChanges::default();
        changes.add_blocks(IVec3::ZERO, IVec3::ONE, "lamp");
        changes.add_values(channel, IVec3::ZERO, IVec3::splat(corner), value);
        assert!(world.apply_changes(&changes).is_err(), "{channel} {value}");
        assert!(changes.is_same(&changes.clone()));
        assert!(corner == 0 || !changes.is_same(&VoxelChanges::default()));
        assert!(world.changes().is_empty());
    }
}

#[test]
fn a_world_knows_its_highest_blocks() {
    const ANY: usize = 0;
    const LAMP: usize = 1;
    let mut world = hills(false, config(true));
    world.set_viewers(&[Viewer::new(Vec3::ZERO, 2)]);
    world.settle();
    let lamp = world.blocks().find("lamp").unwrap();
    let check = |world: &Voxels| {
        let mut found = 0;
        for (cx, cz) in world.columns() {
            for (x, z) in [(0, 0), (3, 9), (15, 15), (7, 7)] {
                let (x, z) = (cx * 16 + x, cz * 16 + z);
                let top = |is: &dyn Fn(u16) -> bool| {
                    let mut down = world.height().rev();
                    down.find(|y| is(world.block(IVec3::new(x, *y, z))))
                };
                assert_eq!(world.top(ANY, x, z), top(&|b| b != 0));
                assert_eq!(world.top(LAMP, x, z), top(&|b| b == lamp));
                found += usize::from(world.top(ANY, x, z).is_some());
            }
        }
        assert!(found > 0);
    };
    assert_eq!(world.top(ANY, 0, 0), None, "not asked for");
    let fits = |b: u16| u8::from(b != 0) << ANY | u8::from(b == lamp) << LAMP;
    world.keep_tops(fits);
    check(&world);
    let top = world.top(ANY, 7, 7).unwrap();
    let at = IVec3::new(7, top + 3, 7);
    world.set(at, "lamp").unwrap();
    assert_eq!(world.top(LAMP, 7, 7), Some(top + 3));
    check(&world);
    // Many at once, and back.
    let changes = world.record(|world| {
        world
            .fill(
                IVec3::new(0, top - 9, 0),
                IVec3::new(15, top + 9, 15),
                "air",
            )
            .unwrap();
    });
    check(&world);
    world.apply_changes(&changes.1).unwrap();
    assert_eq!(world.top(LAMP, 7, 7), Some(top + 3));
    check(&world);
    // Elsewhere, and what was changed is still there on the way back.
    world.set_viewers(&[Viewer::new(Vec3::new(900.0, 0.0, 0.0), 2)]);
    world.settle();
    assert_eq!(world.top(LAMP, 7, 7), None);
    check(&world);
    world.set_viewers(&[Viewer::new(Vec3::ZERO, 2)]);
    world.settle();
    assert_eq!(world.top(LAMP, 7, 7), Some(top + 3));
    check(&world);
}
