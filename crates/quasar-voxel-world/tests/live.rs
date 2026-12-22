//! The running block world: loading, light, edits and geometry.
#![cfg(feature = "live")]
use quasar_math::{IVec3, Vec3};
use quasar_voxel::{AIR, ChannelId, Chunk, Cube16, Orientation, Schema, VoxelSource};
use quasar_voxel_world::live::{
    BlockSet, ChunkState, EDGE, MeshUpdate, Viewer, VoxelChanges, VoxelSetup, Voxels, VoxelsConfig,
};
use quasar_voxel_world::sculpt::{Brush, Mode};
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
    let setup = VoxelSetup::new(blocks);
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
    let [min, max] = world.solid_box(at).unwrap();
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

/// A block world with a hill and a room, and a ship made as another one.
#[test]
fn grids_in_a_world_light_and_shade_it_also_where_it_loads_later() {
    use quasar_math::{DQuat, DVec3};
    use quasar_voxel::{GridId, GridTransform};
    use quasar_voxel_world::{GridLight, GridPlace, LightHost, light_grids};
    let blocks = BlockSet::from_toml(
        r##"
        [[block]]
        name = "stone"
        color = "#888888"
        [[block]]
        name = "lamp"
        color = "#ffcc88"
        light = 14
        "##,
    )
    .unwrap();
    let blocks = Arc::new(blocks);
    let world = || {
        let mut voxels = Voxels::new(VoxelSetup::new(blocks.clone()), VoxelsConfig::default());
        voxels.set_viewers(&[Viewer::new(Vec3::ZERO, 2)]);
        voxels.settle();
        voxels
    };
    let mut ship = world();
    ship.fill(IVec3::ZERO, IVec3::new(8, 0, 3), "stone")
        .unwrap();
    ship.set(IVec3::new(2, 1, 1), "lamp").unwrap();
    let mut land = world();
    land.fill(IVec3::new(-20, 10, -20), IVec3::new(20, 10, 20), "stone")
        .unwrap();
    let mut light = GridLight::new(land.light_config());
    let turn = DQuat::from_rotation_y(0.5);
    let step = |land: &mut Voxels, light: &mut GridLight<_>, x: f64| {
        let at = GridTransform::new(DVec3::new(x, 14.0, 1.0), turn);
        let place = GridPlace::new(at, 1.0);
        light_grids(
            land,
            GridPlace::default(),
            &mut [ship.lit(GridId(1), light, place)],
        );
        (place.transform.position + turn * DVec3::new(2.5, 1.5, 1.5))
            .floor()
            .as_ivec3()
    };
    let same = |land: &Voxels| {
        let reference = land.reference_light();
        let channels = land.channels();
        for c in reference.chunk_coords() {
            for channel in channels.block_light.iter().chain([&channels.sky_light]) {
                for i in 0..4096 {
                    let get =
                        |v: &quasar_voxel::Volume<_>| v.chunk(c).unwrap().get_index(*channel, i);
                    assert_eq!(get(land.volume()), get(&reference), "{c}, {i}");
                }
            }
        }
    };
    let lamp = step(&mut land, &mut light, 0.0);
    assert_eq!(land.light(lamp).block, 14);
    let deck = light.level(IVec3::new(5, 1, 1)).unwrap();
    assert!(deck[0] > 10 && deck[3] == 15, "{deck:?}");
    assert!(land.light(IVec3::new(2, 11, 1)).sky < 15);
    same(&land);
    // The columns around it go and come back with it in them.
    land.set_viewers(&[Viewer::new(Vec3::new(4000.0, 0.0, 0.0), 2)]);
    land.settle();
    assert_eq!(LightHost::light(&mut land, lamp), None);
    step(&mut land, &mut light, 0.0);
    assert_eq!(light.level(IVec3::new(5, 1, 1)).unwrap()[3], 15);
    land.set_viewers(&[Viewer::new(Vec3::ZERO, 2)]);
    land.settle();
    assert_eq!(land.light(lamp).block, 14);
    same(&land);
    let lamp_now = step(&mut land, &mut light, 6.0);
    assert!(lamp_now != lamp && land.light(lamp_now).block == 14);
    same(&land);
    light.remove(GridId(1), &mut land);
    assert_eq!(land.light(lamp_now).block, 0);
    same(&land);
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
