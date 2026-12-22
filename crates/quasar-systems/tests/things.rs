//! Things that the game saves and loads itself, when it wants.
use quasar_components::voxel::VoxelWorld;
use quasar_components::{AssetRoot, ComponentsPlugin, Level, Persistent, Transform};
use quasar_ecs::prelude::*;
use quasar_math::{DVec3, IVec3};
use quasar_runtime::App;
use quasar_systems::saves::{Commit, Saves, SavesPlugin, Slots, ThingNews, ThingSaves, save_now};
use quasar_systems::voxel::{VoxelPlugin, Voxels, split_off};
use std::fs;
use std::path::Path;
use std::time::SystemTime;

const BLOCKS: &str = r##"
[[block]]
name = "stone"
color = "#808080"
[[block]]
name = "wood"
color = "#806040"
"##;

fn game(folder: &Path) -> App {
    fs::write(folder.join("blocks.toml"), BLOCKS).unwrap();
    let mut app = App::new();
    app.insert_resource(AssetRoot(folder.to_owned()))
        .add_plugins((
            ComponentsPlugin::default(),
            VoxelPlugin,
            SavesPlugin::new(folder.join("saves")),
        ));
    app
}

fn in_place(folder: &Path) -> Slots {
    Slots::new(folder.join("worlds")).in_place(".quasar")
}

/// A hull of stone that is 40 long, over two files.
fn ship(app: &mut App) -> Entity {
    let ship = (
        VoxelWorld::grid("blocks.toml"),
        Name::new("ship"),
        Transform::from_xyz(100.0, 9.0, 0.0),
    );
    let ship = app.world_mut().spawn(ship).id();
    quasar_systems::voxel::load_now(app.world_mut());
    let mut blocks = app.world_mut().get_mut::<Voxels>(ship).unwrap();
    let (from, to) = (IVec3::new(-20, 0, 0), IVec3::new(19, 2, 3));
    blocks.fill(from, to, "stone").unwrap();
    app.run_ticks(1);
    ship
}

fn id_of(app: &App, thing: Entity) -> GameUuid {
    *app.world().get::<GameUuid>(thing).unwrap()
}

fn block(app: &App, ship: Entity, at: [i32; 3]) -> String {
    let blocks = app.world().get::<Voxels>(ship).expect("it has blocks");
    blocks.name(IVec3::from(at)).to_owned()
}

fn load(app: &mut App, things: &mut ThingSaves, id: GameUuid) -> Entity {
    things.load(id);
    let news = things.update(app.world_mut());
    match &news[..] {
        [
            ThingNews::Loaded {
                entity, problems, ..
            },
        ] if problems.is_empty() => *entity,
        news => panic!("{news:?}"),
    }
}

fn save(app: &mut App, things: &mut ThingSaves, commit: Commit) {
    let number = things.save(app.world_mut(), commit).unwrap();
    let news = things.update(app.world_mut());
    assert_eq!(news, [ThingNews::Saved(number)]);
}

/// The files of a world and when they were written.
fn files(folder: &Path) -> Vec<(String, SystemTime)> {
    let saved = in_place(folder).newest("north").unwrap().unwrap();
    let time = |f: &String| fs::metadata(saved.path.join(f)).unwrap().modified();
    let files = saved.info.files.keys();
    files.map(|f| (f.clone(), time(f).unwrap())).collect()
}

#[test]
fn a_ship_is_saved_on_its_own() {
    for slots in [in_place, |folder: &Path| Slots::new(folder.join("worlds"))] {
        let folder = tempfile::tempdir().unwrap();
        let mut app = game(folder.path());
        let mut things = ThingSaves::open(app.world_mut(), slots(folder.path()), "north").unwrap();
        let ship = ship(&mut app);
        let captain = (Name::new("captain"), Transform::from_xyz(0.0, 3.0, 0.0));
        app.world_mut().entity_mut(ship).with_child(captain);
        let number = things
            .save(app.world_mut(), Commit::new().put(ship))
            .unwrap();
        let id = id_of(&app, ship);
        // What comes after it is not in it, and the ship may go at once.
        app.world_mut().despawn(ship);
        assert!(things.is_busy());
        let (_, place) = things.things().next().unwrap();
        assert_eq!(place.at, DVec3::new(100.0, 9.0, 0.0));
        // It counts whole chunks.
        assert!((20.0..40.0).contains(&place.reach), "{place:?}");
        // It is asked for before it is on the disk.
        things.load(id);
        let news = things.update(app.world_mut());
        let [ThingNews::Saved(n), ThingNews::Loaded { entity: ship, .. }] = news[..] else {
            panic!("{news:?}");
        };
        assert_eq!(n, number);
        assert_eq!(block(&app, ship, [-20, 2, 3]), "stone");
        assert!(app.world().get::<Persistent>(ship).is_none());
        app.world_mut().despawn(ship);

        // In the next run.
        let mut app = game(folder.path());
        let mut things = ThingSaves::open(app.world_mut(), slots(folder.path()), "north").unwrap();
        assert_eq!(things.things().count(), 1);
        let ship = load(&mut app, &mut things, id);
        assert_eq!(block(&app, ship, [19, 2, 3]), "stone");
        assert_eq!(block(&app, ship, [20, 2, 3]), "air");
        let crew = app.world().get::<Children>(ship).unwrap();
        assert_eq!(crew.len(), 1);
        // It can't be there twice, and new things get other IDs.
        things.load(id);
        let news = things.update(app.world_mut());
        assert!(matches!(news[..], [ThingNews::LoadFailed { .. }]));
        let next = app.world_mut().resource_mut::<Uuids>().allocate();
        assert!(next > id);
    }
}

#[test]
fn only_what_changed_is_written() {
    let folder = tempfile::tempdir().unwrap();
    let mut app = game(folder.path());
    let slots = in_place(folder.path());
    let mut things = ThingSaves::open(app.world_mut(), slots, "north").unwrap();
    let (one, other) = (ship(&mut app), ship(&mut app));
    save(&mut app, &mut things, Commit::new().put(one).put(other));
    let before = files(folder.path());
    assert_eq!(before.len(), 2 + 4);
    let mut blocks = app.world_mut().get_mut::<Voxels>(one).unwrap();
    blocks.set(IVec3::new(5, 3, 0), "wood").unwrap();
    save(&mut app, &mut things, Commit::new().put(one));
    let after = files(folder.path());
    let changed = before.iter().filter(|f| !after.contains(f));
    let changed: Vec<_> = changed.map(|(f, _)| f.clone()).collect();
    let id = id_of(&app, one).0;
    let expected = [
        format!("blocks/{id:x}/0.0.json"),
        format!("things/{id:x}.json"),
    ];
    assert_eq!(changed, expected);

    // A part without any blocks has no file, and is not missed.
    let mut blocks = app.world_mut().get_mut::<Voxels>(one).unwrap();
    let (from, to) = (IVec3::new(-20, 0, 0), IVec3::new(-1, 2, 3));
    blocks.fill(from, to, "air").unwrap();
    save(&mut app, &mut things, Commit::new().put(one));
    assert_eq!(files(folder.path()).len(), 2 + 3);
    let id = id_of(&app, one);
    app.world_mut().despawn(one);
    let one = load(&mut app, &mut things, id);
    assert_eq!(block(&app, one, [5, 3, 0]), "wood");
    assert_eq!(block(&app, one, [-1, 0, 0]), "air");

    // The save of the whole game has nothing to do with it.
    app.world_mut().resource_mut::<Saves>().start("a", "A");
    save_now(app.world_mut()).unwrap();
    let saved = app.world().resource::<Saves>().list().remove(0);
    let files: Vec<_> = saved.info.files.into_keys().collect();
    assert_eq!(files, ["world.json"]);
}

/// Both halves and the ground they came from are saved at once.
#[test]
fn a_ship_breaks_in_two() {
    let folder = tempfile::tempdir().unwrap();
    let world = folder.path().join("worlds/north");
    fs::create_dir_all(&world).unwrap();
    fs::write(world.join("session.lock"), "mine").unwrap();
    let mut app = game(folder.path());
    let slots = in_place(folder.path());
    let mut things = ThingSaves::open(app.world_mut(), slots.clone(), "north").unwrap();
    let ship = ship(&mut app);
    save(&mut app, &mut things, Commit::new().put(ship));
    let bow: Vec<IVec3> = (0..12).map(|i| IVec3::new(19, i % 3, i / 3)).collect();
    let bow = split_off(app.world_mut(), ship, &bow).unwrap();
    app.world_mut().flush();
    let ground = Commit::new().file("areas/3.-7", vec![1, 2]);
    save(&mut app, &mut things, ground.put(ship).put(bow));
    let (ship, bow) = (id_of(&app, ship), id_of(&app, bow));

    let mut app = game(folder.path());
    let mut things = ThingSaves::open(app.world_mut(), slots.clone(), "north").unwrap();
    assert_eq!(things.files().collect::<Vec<_>>(), ["areas/3.-7"]);
    assert_eq!(things.read_file("areas/3.-7").unwrap(), [1, 2]);
    let one = load(&mut app, &mut things, ship);
    assert_eq!(block(&app, one, [19, 0, 0]), "air");
    assert_eq!(block(&app, one, [18, 0, 0]), "stone");
    let other = load(&mut app, &mut things, bow);
    assert_eq!(block(&app, other, [19, 2, 3]), "stone");
    assert_eq!(block(&app, other, [18, 2, 3]), "air");

    // One lands: it goes, with all its files.
    let landed = Commit::new().remove(bow).remove_file("areas/3.-7");
    save(&mut app, &mut things, landed);
    assert_eq!(things.files().count(), 0);
    assert_eq!(things.things().count(), 1);
    let left = files(folder.path());
    assert!(
        left.iter()
            .all(|(f, _)| f.contains(&format!("{:x}", ship.0)))
    );
    save(&mut app, &mut things, Commit::new().remove(ship));
    let left: Vec<_> = fs::read_dir(&world).unwrap().collect();
    assert_eq!(left.len(), 2, "{left:?}");
    assert!(world.join("session.lock").exists());
    let empty = ThingSaves::open(app.world_mut(), slots, "north").unwrap();
    assert_eq!(empty.things().count(), 0);
}

/// A turret is taken off one ship and is a thing of its own then.
#[test]
fn a_grid_goes_from_one_thing_to_another() {
    let folder = tempfile::tempdir().unwrap();
    let mut app = game(folder.path());
    let mut things = ThingSaves::open(app.world_mut(), in_place(folder.path()), "north").unwrap();
    let (hull, turret) = (ship(&mut app), ship(&mut app));
    app.world_mut().entity_mut(turret).insert(ChildOf(hull));
    save(&mut app, &mut things, Commit::new().put(hull));
    assert_eq!(things.things().count(), 1);
    app.world_mut().entity_mut(turret).remove::<ChildOf>();
    save(&mut app, &mut things, Commit::new().put(hull).put(turret));
    let id = id_of(&app, turret);
    app.world_mut().despawn(turret);
    let turret = load(&mut app, &mut things, id);
    assert_eq!(block(&app, turret, [-20, 0, 0]), "stone");
    assert_eq!(files(folder.path()).len(), 2 + 4);
}

#[test]
fn what_could_not_be_written_is_tried_again() {
    let folder = tempfile::tempdir().unwrap();
    let mut app = game(folder.path());
    let slots = in_place(folder.path());
    let mut things = ThingSaves::open(app.world_mut(), slots.clone(), "north").unwrap();
    let ship = ship(&mut app);
    // There is no place for it.
    fs::write(folder.path().join("worlds"), "").unwrap();
    things
        .save(app.world_mut(), Commit::new().put(ship))
        .unwrap();
    let id = id_of(&app, ship);
    let news = things.update(app.world_mut());
    assert!(matches!(news[..], [ThingNews::SaveFailed(_)]), "{news:?}");
    app.world_mut().despawn(ship);
    // Not in every tick.
    assert!(things.update(app.world_mut()).is_empty());
    assert!(things.finish(app.world_mut()).is_err());
    fs::remove_file(folder.path().join("worlds")).unwrap();
    things.finish(app.world_mut()).unwrap();
    assert!(!things.is_busy());
    let ship = load(&mut app, &mut things, id);
    assert_eq!(block(&app, ship, [0, 0, 0]), "stone");

    // Mistakes in the call are told at once, and nothing is noted.
    let level = folder.path().join("worlds/north/level.dat");
    fs::write(&level, "mine").unwrap();
    for bad in ["level.dat", "../x", "things/1.json"] {
        let commit = Commit::new().file(bad, Vec::new());
        assert!(things.save(app.world_mut(), commit).is_err(), "{bad}");
    }
    assert!(!things.is_busy());

    // One that is damaged doesn't take the others along.
    let other = self::ship(&mut app);
    save(&mut app, &mut things, Commit::new().put(other));
    let file = format!("worlds/north/things/{:x}.json", id.0);
    fs::write(folder.path().join(file), "{").unwrap();
    let things = ThingSaves::open(app.world_mut(), slots, "north").unwrap();
    assert_eq!(things.things().count(), 1);
    assert_eq!(things.problems().len(), 1);
}

#[test]
fn things_go_back_to_their_level() {
    let folder = tempfile::tempdir().unwrap();
    let mut app = game(folder.path());
    let mut things = ThingSaves::open(app.world_mut(), in_place(folder.path()), "north").unwrap();
    let level = Level {
        name: "The Deep".into(),
        ..Level::default()
    };
    let deep = app.world_mut().spawn(level).id();
    let ship = ship(&mut app);
    app.world_mut().entity_mut(ship).insert(ChildOf(deep));
    app.run_ticks(1);
    // In the background, as in a window.
    app.world_mut().resource_mut::<Saves>().background = Some(true);
    things
        .save(app.world_mut(), Commit::new().put(ship))
        .unwrap();
    let id = id_of(&app, ship);
    app.world_mut().despawn(ship);
    things.load(id);
    assert_eq!(
        things.things().next().unwrap().1.level.as_deref(),
        Some("The Deep")
    );
    let mut news = Vec::new();
    while things.is_busy() {
        news.extend(things.update(app.world_mut()));
        app.run_ticks(1);
    }
    let [ThingNews::Saved(1), ThingNews::Loaded { entity, .. }] = news[..] else {
        panic!("{news:?}");
    };
    assert_eq!(app.world().get::<ChildOf>(entity).unwrap().parent(), deep);
}
