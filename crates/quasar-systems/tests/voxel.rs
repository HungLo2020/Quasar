//! Block worlds as components.
use quasar_components::render::PreviewEye;
use quasar_components::{AssetRoot, Camera, GlobalTransform, Transform};
use quasar_ecs::prelude::*;
use quasar_math::{IVec3, Vec3};
use quasar_runtime::{App, Extract, TimeSource};
use quasar_systems::voxel::*;

const BLOCKS: &str = r##"
[[block]]
name = "grass"
color = "#50a040"
[[block]]
name = "stone"
color = "#808080"
[[block]]
name = "lamp"
color = "#ffe0a0"
light = 12
"##;

struct Game {
    app: App,
    _dir: tempfile::TempDir,
}

fn game() -> Game {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("blocks.toml"), BLOCKS).unwrap();
    let mut app = App::new();
    app.set_time_source(TimeSource::Fixed(std::time::Duration::from_millis(50)));
    app.insert_resource(AssetRoot::folder(dir.path()));
    app.add_plugins(VoxelPlugin);
    app.startup();
    Game { app, _dir: dir }
}

impl Game {
    fn voxels(&self, world: Entity) -> &Voxels {
        self.app.world().get::<Voxels>(world).expect("running")
    }

    fn voxels_mut(&mut self, world: Entity) -> Mut<'_, Voxels> {
        self.app.world_mut().get_mut::<Voxels>(world).unwrap()
    }

    fn problem(&self, world: Entity) -> Option<String> {
        Some(self.app.world().get::<VoxelProblem>(world)?.0.clone())
    }

    fn set(&mut self, world: Entity, change: impl FnOnce(&mut VoxelWorld)) {
        change(&mut self.app.world_mut().get_mut::<VoxelWorld>(world).unwrap());
        self.app.run_ticks(1);
    }
}

fn hills() -> VoxelWorld {
    VoxelWorld {
        distance: 2,
        ..VoxelWorld::new("blocks.toml").with_terrain("hills", 7)
    }
}

#[test]
fn blocks_load_around_whoever_looks() {
    let mut game = game();
    let world = game.app.world_mut().spawn(hills()).id();
    game.app.run_ticks(1);
    assert_eq!(game.voxels(world).stats().columns, 0, "nobody looks");

    // The active camera, wherever the world is and however large.
    let placed = placed(Vec3::new(100.0, 0.0, 0.0), 0.5);
    let camera = (Camera::default(), Transform::from_xyz(100.0, 20.0, 80.0));
    let camera = game.app.world_mut().spawn(camera).id();
    game.app.world_mut().entity_mut(world).insert(placed);
    game.app.run_ticks(1);
    assert!(game.voxels(world).has_column(0, 10));
    assert!(!game.voxels(world).has_column(0, 5));
    let at = *game.app.world().get::<GlobalTransform>(world).unwrap();
    let cell = cell_at(&at, Vec3::new(100.9, 0.0, 80.0));
    assert_eq!(cell, IVec3::new(1, 0, 160));

    // Viewers instead, each as far as it says.
    for (x, distance) in [(0.0, 0), (500.0, 1)] {
        let viewer = (VoxelViewer { distance }, Transform::from_xyz(x, 0.0, 0.0));
        game.app.world_mut().spawn(viewer);
    }
    game.app.run_ticks(20);
    let voxels = game.voxels(world);
    assert!(voxels.has_column(-13, 0) && voxels.has_column(50, 0));
    assert!(!voxels.has_column(0, 10), "the camera does not count now");

    game.app.world_mut().despawn(camera);
    game.app
        .world_mut()
        .entity_mut(world)
        .remove::<VoxelWorld>();
    game.app.run_ticks(1);
    assert!(game.app.world().get::<Voxels>(world).is_none());
}

#[test]
fn the_same_seed_is_the_same_world() {
    let mut names = Vec::new();
    for seed in [7, 7, 8] {
        let mut game = game();
        game.app.world_mut().spawn(VoxelViewer::default());
        let world = VoxelWorld { seed, ..hills() };
        let world = game.app.world_mut().spawn(world).id();
        game.app.run_ticks(1);
        let voxels = game.voxels(world);
        let cells = (-20_000..20_000)
            .map(|i: i32| IVec3::new(i % 40, i / 1600, i.div_euclid(40).rem_euclid(40) - 20));
        names.push(cells.map(|c| voxels.name(c).to_owned()).collect::<Vec<_>>());
    }
    assert_eq!(names[0], names[1]);
    assert_ne!(names[0], names[2]);
}

#[test]
fn what_was_built_stays() {
    let mut game = game();
    game.app.world_mut().spawn(VoxelViewer::default());
    let world = game.app.world_mut().spawn(hills()).id();
    game.app.run_ticks(1);
    let at = IVec3::new(3, 50, 3);
    game.voxels_mut(world).set(at, "lamp").unwrap();
    // Another kind of ground, and more blocks in the file.
    game.set(world, |w| w.terrain = "flat".into());
    assert_eq!(game.voxels(world).name(at), "lamp");
    assert_eq!(game.voxels(world).name(IVec3::ZERO), "air");
    assert_eq!(game.voxels(world).name(-IVec3::Y), "grass");

    // Saved, and opened in another game.
    let text = game.voxels(world).changes().to_json();
    let file = game
        .app
        .world()
        .resource::<AssetRoot>()
        .disk_path("built.json");
    std::fs::write(file.unwrap(), text).unwrap();
    game.set(world, |w| w.changes = "built.json".into());
    assert_eq!(game.voxels(world).name(at), "lamp");
    // A look at it does not start it again.
    game.voxels_mut(world).set(at, "stone").unwrap();
    game.set(world, |w| w.sky_brightness = 0.2);
    assert_eq!(game.voxels(world).name(at), "stone");
}

#[test]
fn mistakes_are_told() {
    let mut game = game();
    let world = game.app.world_mut().spawn(VoxelWorld::default()).id();
    game.app.run_ticks(1);
    assert!(game.problem(world).unwrap().contains("no block file"));
    game.set(world, |w| w.blocks = "bricks.toml".into());
    assert!(game.problem(world).unwrap().contains("bricks.toml"));
    game.set(world, |w| {
        w.blocks = "blocks.toml".into();
        w.terrain = "ocean".into();
    });
    let problem = game.problem(world).unwrap();
    assert!(problem.contains("ocean") && problem.contains("flat, hills"));
    let mut terrains = game.app.world_mut().resource_mut::<VoxelTerrains>();
    terrains.add("ocean", |_, setup| Ok(setup));
    game.set(world, |w| w.seed = 2);
    assert_eq!(game.problem(world), None);
    game.voxels(world);
}

#[test]
fn lent_blocks_stay_until_they_are_taken_back() {
    let mut game = game();
    let of = hills();
    let world = game.app.world_mut().spawn(of.clone()).id();
    let mut own = create(game.app.world(), &of).unwrap();
    let at = IVec3::new(0, 90, 0);
    own.set(at, "lamp").unwrap();
    lend(game.app.world_mut(), world, Ok(own));
    game.app.run_ticks(1);
    // Long enough for another look at the block file.
    std::thread::sleep(std::time::Duration::from_millis(1100));
    game.app.run_ticks(2);
    assert_eq!(game.voxels(world).name(at), "lamp");
    assert!(take_back(game.app.world_mut(), world).is_some());
}

#[test]
fn a_tool_can_look_without_running_it() {
    let mut game = game();
    game.app.world_mut().spawn(Camera::default());
    let world = game.app.world_mut().spawn(hills()).id();
    game.app
        .insert_resource(PreviewEye {
            position: [1000.0, 0.0, 0.0],
            wait: false,
        })
        .world_mut()
        .run_schedule(Extract);
    let start = std::time::Instant::now();
    while !game.voxels(world).is_settled() {
        assert!(start.elapsed().as_secs() < 30);
        game.app.world_mut().run_schedule(Extract);
    }
    assert!(game.voxels(world).has_column(62, 0));
    assert!(!game.voxels(world).has_column(0, 0));
}

/// What the editor and remote control ask about a block.
#[cfg(feature = "voxel-tools")]
#[test]
fn tools_can_ask_about_a_block() {
    use serde_json::json;
    let mut game = game();
    let app = &mut game.app;
    let world = VoxelWorld {
        distance: 2,
        ..VoxelWorld::new("blocks.toml")
    };
    let world = app.world_mut().spawn(world).id();
    app.world_mut().spawn(VoxelViewer::default());
    app.run_ticks(2);
    let mut ask = |args| inspect(app.world_mut(), &args);
    let below = ask(json!({"origin": [3.5, 9.0, 4.5], "direction": [0, -1, 0]})).unwrap();
    assert_eq!(below["cell"], json!([3, -1, 4]));
    assert_eq!(below["block"], "grass");
    assert_eq!(below["chunk"]["state"], "loaded");
    assert_eq!(below["chunk"]["edited"], false);
    let above = ask(json!({"cell": [3, 0, 4]})).unwrap();
    assert_eq!(
        (&above["block"], &above["light"]["sky"]),
        (&json!("air"), &json!(15))
    );
    let up = json!({"origin": [3.5, 9.0, 4.5], "direction": [0, 1, 0]});
    assert_eq!(ask(up).unwrap(), json!(null));
    assert!(ask(json!({})).is_err());
    assert!(ask(json!({"cell": [0, 0, 0], "node": "other"})).is_err());

    // A tool can hand the entity blocks it made itself, and take them back.
    let of = app.world().get::<VoxelWorld>(world).unwrap().clone();
    let mut own = create(app.world(), &of).unwrap();
    own.set(IVec3::new(3, 0, 4), "grass").unwrap();
    lend(app.world_mut(), world, Ok(own));
    app.run_ticks(1);
    let mut ask = |args| inspect(app.world_mut(), &args);
    assert_eq!(ask(json!({"cell": [3, 0, 4]})).unwrap()["block"], "grass");
    let own = take_back(app.world_mut(), world).unwrap();
    assert!(own.is_settled(), "it loaded around the viewer");
    assert!(!has_same_blocks(
        &of,
        &VoxelWorld {
            seed: 5,
            ..of.clone()
        }
    ));
    assert!(has_same_blocks(
        &of,
        &VoxelWorld {
            distance: 5,
            ..of.clone()
        }
    ));
}

#[test]
fn what_the_player_looks_at_gets_its_shape_first() {
    let mut game = game();
    let world = game.app.world_mut();
    let flat = VoxelWorld::new("blocks.toml").with_terrain("flat", 0);
    let blocks = world.spawn(flat).id();
    for x in [-400.0, 400.0] {
        let viewer = (
            VoxelViewer { distance: 6 },
            Transform::from_xyz(x, 1.0, 0.0),
        );
        world.spawn(viewer);
    }
    world.spawn((Camera::default(), Transform::from_xyz(400.0, 2.0, 0.0)));
    game.app.run_ticks(1);
    let shapes = game.voxels(blocks).feed().subscribe();
    game.app.world_mut().run_schedule(Extract);
    let first: Vec<i32> = shapes.take().iter().map(|(at, _)| at.x).collect();
    assert!(
        !first.is_empty() && first.iter().all(|x| *x > 0),
        "{first:?}"
    );
}

#[test]
fn what_was_built_is_not_laid_over_another_world() {
    let mut game = game();
    game.app.world_mut().spawn(VoxelViewer::default());
    let world = game.app.world_mut().spawn(hills()).id();
    game.app.run_ticks(1);
    let at = IVec3::new(3, 40, 4);
    game.voxels_mut(world).set(at, "lamp").unwrap();
    // A mistake in the other one: what is there stays.
    let file = game._dir.path().join("other.json");
    std::fs::write(&file, "{").unwrap();
    game.set(world, |w| w.changes = "other.json".into());
    assert!(game.problem(world).is_some());
    assert_eq!(game.voxels(world).name(at), "lamp");
    std::fs::remove_file(&file).unwrap();
    game.set(world, |w| w.seed = 8);
    assert_eq!(game.problem(world), None);
    assert_eq!(game.voxels(world).name(at), "air");
}

#[test]
fn a_mended_file_is_used_while_an_older_world_shows() {
    let mut game = game();
    game.app.insert_resource(VoxelLoading::Background);
    game.app.world_mut().spawn(VoxelViewer::default());
    let world = game.app.world_mut().spawn(hills()).id();
    game.app.run_ticks(1);
    let file = game._dir.path().join("other.json");
    std::fs::write(&file, "{").unwrap();
    game.set(world, |w| w.changes = "other.json".into());
    assert!(game.problem(world).is_some());
    std::fs::remove_file(&file).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(1100));
    game.app.run_ticks(1);
    assert_eq!(game.problem(world), None);
}
