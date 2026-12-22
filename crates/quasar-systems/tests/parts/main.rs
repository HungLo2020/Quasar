//! A game with its own light rules, save format and network format on
//! Quasar's plugins, which does exactly the same as an old game that was
//! written by hand.
mod old;

use quasar_components::{AssetRoot, ComponentsPlugin, EachPlayer, Persistent, Transform};
use quasar_ecs::prelude::*;
use quasar_math::{IVec3, UVec3, Vec3};
use quasar_net::{LinkConditions, MemoryNetwork};
use quasar_reflect::ReflectExt;
use quasar_runtime::{App, FixedTick};
use quasar_scene::Scene;
use quasar_systems::check::{Check, CheckError, CheckPlugin, Compared, SideBySide};
use quasar_systems::multiplayer::wire::{self, FromHost, FromPlayer, Inputs, Moves, NetFormat};
use quasar_systems::multiplayer::*;
use quasar_systems::saves::{self, SaveFormat, SavePart, Saves, SavesPlugin};
use quasar_systems::scenes::{self, Scenes, ScenesPlugin};
use quasar_systems::voxel::{VoxelPlugin, VoxelTerrains, Voxels};
use quasar_voxel::{Chunk, Cube16, Schema, VoxelSource};
use quasar_voxel_world::LightKind;
use quasar_voxel_world::live::{
    BlockMesher, Fall, Mismatches, VoxelChanges, VoxelLight, VoxelSetup,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::path::{Path, PathBuf};
use std::sync::Arc;

const TICKS: u64 = 60;

/// The old game's light: it loses 2 on each step.
struct OldLight;

impl VoxelLight for OldLight {
    fn cost(&self, block: u16, light: LightKind, fall: Fall) -> Option<u8> {
        match (block, light, fall) {
            (old::AIR, LightKind::Sky, Fall::Full) => Some(0),
            (old::AIR, ..) => Some(2),
            (old::WATER, ..) => Some(5),
            _ => None,
        }
    }
    fn emission(&self, block: u16, _: usize) -> u8 {
        if block == old::LAMP { 14 } else { 0 }
    }
}

/// The old game's ground, with a mistake in one cell if there is one.
#[derive(Clone, Copy, Default)]
struct OldGround {
    mistake: Option<IVec3>,
}

impl VoxelSource<Cube16> for OldGround {
    fn generate(&self, schema: &Schema, coord: IVec3, _: u32, chunk: &mut Chunk<Cube16>) {
        let block = schema.find::<u16>("block").expect("there are blocks");
        for i in 0..4096u32 {
            let at = UVec3::new(i % 16, i / 256, i / 16 % 16);
            let cell = coord * 16 + at.as_ivec3();
            let mut value = old::ground(cell);
            if self.mistake == Some(cell) {
                value = old::STONE;
            }
            chunk.set(schema, block, at, value);
        }
    }
}

/// The old game's files: its own names, and one line for each block.
struct OldFiles;

impl SaveFormat for OldFiles {
    fn file(&self, part: &SavePart) -> String {
        match part {
            SavePart::Blocks { world, at } => format!("{world}.{}.{}.old", at[0], at[1]),
            other => format!("{}.reversed", other.file()),
        }
    }
    fn part(&self, file: &str) -> Option<SavePart> {
        if let Some(file) = file.strip_suffix(".reversed") {
            return SavePart::of(file);
        }
        let mut parts = file.strip_suffix(".old")?.rsplitn(3, '.');
        let z = parts.next()?.parse().ok()?;
        let x = parts.next()?.parse().ok()?;
        let world = parts.next()?.to_owned();
        Some(SavePart::Blocks { world, at: [x, z] })
    }
    fn write(&self, _: &SavePart, text: String) -> Result<Vec<u8>, String> {
        Ok(text.into_bytes().into_iter().rev().collect())
    }
    fn read(&self, _: &SavePart, mut bytes: Vec<u8>) -> Result<String, String> {
        bytes.reverse();
        String::from_utf8(bytes).map_err(|e| e.to_string())
    }
    fn write_blocks(&self, _: &SavePart, blocks: &VoxelChanges) -> Result<Vec<u8>, String> {
        let mut out = String::new();
        for (a, b, name) in blocks.blocks() {
            for (x, y, z) in old::cells(a, b) {
                out += &format!("{x} {y} {z} {name}\n");
            }
        }
        Ok(out.into_bytes())
    }
    fn read_blocks(&self, _: &SavePart, bytes: Vec<u8>) -> Result<VoxelChanges, String> {
        let text = String::from_utf8(bytes).map_err(|e| e.to_string())?;
        let mut changes = VoxelChanges::default();
        for line in text.lines() {
            let wrong = || format!("not a block: {line}");
            let words: Vec<&str> = line.splitn(4, ' ').collect();
            let [x, y, z, name] = words[..] else {
                return Err(wrong());
            };
            let number = |v: &str| v.parse().map_err(|_| wrong());
            let at = IVec3::new(number(x)?, number(y)?, number(z)?);
            changes.add_blocks(at, at, name);
        }
        Ok(changes)
    }
}

/// The old game's packets: a mark, then the message, all in one format.
#[derive(Debug)]
struct OldPackets;

const MARK: &[u8] = b"OLD";

fn packed(message: &impl Serialize) -> Vec<u8> {
    let text = serde_json::to_vec(message).expect("plain data");
    [MARK, &text].concat()
}

fn unpacked<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> Option<T> {
    serde_json::from_slice(bytes.strip_prefix(MARK)?).ok()
}

impl NetFormat for OldPackets {
    fn write_from_host(&self, message: &FromHost) -> Vec<u8> {
        packed(message)
    }
    fn read_from_host(&self, bytes: &[u8]) -> Option<FromHost> {
        unpacked(bytes)
    }
    fn write_from_player(&self, message: &FromPlayer) -> Vec<u8> {
        packed(message)
    }
    fn read_from_player(&self, bytes: &[u8]) -> Option<FromPlayer> {
        unpacked(bytes)
    }
    fn write_moves(&self, moves: &Moves) -> Vec<Vec<u8>> {
        let all = packed(moves);
        if all.len() <= wire::PACKET {
            return vec![all];
        }
        // Half of it, and half of that if it has to be.
        let part = |first: bool| {
            let mut part = moves.clone();
            for from in &mut part.from {
                let half = from.moved.len() / 2;
                match first {
                    true => from.moved.truncate(half),
                    false => drop(from.moved.drain(..half)),
                }
            }
            part.from.retain(|f| !f.moved.is_empty());
            self.write_moves(&part)
        };
        [part(true), part(false)].concat()
    }
    fn read_moves(&self, bytes: &[u8]) -> Option<Moves> {
        unpacked(bytes)
    }
    fn write_inputs(&self, inputs: &Inputs) -> Vec<u8> {
        let mut inputs = inputs.clone();
        while packed(&inputs).len() > wire::PACKET {
            inputs.ticks.remove(0);
            inputs.first += 1;
        }
        packed(&inputs)
    }
    fn read_inputs(&self, bytes: &[u8]) -> Option<Inputs> {
        unpacked(bytes)
    }
}

#[derive(Component, Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
struct Fox {
    steps: u32,
}

/// What the old game had in one big function.
fn play(
    mut foxes: Query<(&mut Fox, &mut Transform)>,
    mut lands: Query<&mut Voxels>,
    mut commands: Commands,
) {
    for (mut fox, mut at) in &mut foxes {
        fox.steps += 1;
        at.translation += old::step(fox.steps);
        let Some(name) = old::built_at(fox.steps) else {
            continue;
        };
        for mut land in &mut lands {
            let cell = at.translation.floor().as_ivec3();
            land.set(cell, name).expect("a known block");
        }
        if fox.steps == 40 {
            commands.spawn((Name::new("cub"), Persistent, Transform::default()));
        }
    }
}

struct Game {
    app: App,
    _folder: tempfile::TempDir,
}

/// How a game is to be made.
#[derive(Clone, Default)]
struct Parts {
    ground: OldGround,
    usual_light: bool,
    usual_files: bool,
}

fn game(parts: Parts) -> Game {
    let folder = tempfile::tempdir().unwrap();
    std::fs::write(folder.path().join("blocks.toml"), old::BLOCKS).unwrap();
    let mut app = App::new();
    let saves = SavesPlugin::new(folder.path().join("saves"));
    app.insert_resource(AssetRoot(folder.path().to_owned()))
        .add_plugins((
            ComponentsPlugin::default(),
            ScenesPlugin::new(folder.path()),
            VoxelPlugin,
            match parts.usual_files {
                true => saves,
                false => saves.with_format(saves::Checked(OldFiles)),
            },
        ))
        .register_component::<Fox>()
        .add_systems(FixedTick, play);
    let mut terrains = app.world_mut().resource_mut::<VoxelTerrains>();
    terrains.add("old", move |_, setup| Ok(setup.with_source(parts.ground)));
    if !parts.usual_light {
        terrains.always(|_, setup| Ok(setup.with_light(OldLight)));
    }
    let valley = Scene::builder("valley")
        .node("land", |n| {
            n.component(
                "VoxelWorld",
                json!({"blocks": "blocks.toml", "terrain": "old", "bottom": 0,
                       "height": old::HEIGHT, "distance": 1}),
            )
        })
        .node("eye", |n| {
            n.component("Transform", json!({"translation": [8.0, 0.0, 8.0]}))
                .component("VoxelViewer", json!({}))
        })
        .node("fox", |n| {
            n.component("Transform", json!({"translation": old::START.to_array()}))
                .component("Fox", json!({"steps": 0}))
                .component("Persistent", json!(null))
        })
        .build();
    let mut scenes = app.world_mut().resource_mut::<Scenes>();
    scenes.define("valley", valley);
    scenes::open_now(app.world_mut(), "valley").unwrap();
    Game {
        app,
        _folder: folder,
    }
}

/// What both the old and the new game know.
fn compared() -> Compared {
    Compared::new()
        .only::<Fox>()
        .only::<Transform>()
        .named(|world, entity| {
            let node = world.get::<quasar_scene::ecs::SceneId>(entity);
            node.map(|n| n.0.clone())
        })
        .with(|_, state| {
            // The old game had no things for them.
            state.remove("eye");
            state.remove("land");
        })
}

fn recording() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/parts/old.jsonl")
}

/// `QUASAR_BLESS=1` writes the recording again, from the old game.
#[test]
fn the_new_game_does_what_the_old_one_did() {
    if std::env::var("QUASAR_BLESS").is_ok_and(|v| v == "1") {
        let mut app = App::new();
        app.insert_resource(old::Game::new())
            .add_systems(FixedTick, |mut game: ResMut<old::Game>| game.tick())
            .add_plugins(CheckPlugin::record(
                recording(),
                Compared::new().with(old::show),
            ));
        app.run_ticks(TICKS);
        assert_eq!(app.world().resource::<Check>().result(), Ok(TICKS));
    }
    let mut new = game(Parts::default());
    new.app
        .add_plugins(CheckPlugin::against(recording(), compared()));
    new.app.run_ticks(TICKS);
    if let Err(e) = new.app.world().resource::<Check>().result() {
        panic!("{e}");
    }
    new.app.run_ticks(1);
    let check = new.app.world().resource::<Check>();
    assert_eq!((check.result(), check.is_on()), (Ok(TICKS), false));
}

fn difference(parts: Parts) -> String {
    let mut wrong = game(parts);
    wrong
        .app
        .add_plugins(CheckPlugin::against(recording(), compared()));
    wrong.app.run_ticks(TICKS);
    match wrong.app.world().resource::<Check>().result() {
        Err(CheckError::Different(all)) => all.to_string(),
        other => panic!("nothing found: {other:?}"),
    }
}

#[test]
fn one_wrong_block_is_found_with_its_place() {
    let mistake = Some(IVec3::new(3, 1, -2));
    let found = difference(Parts {
        ground: OldGround { mistake },
        ..Parts::default()
    });
    assert_eq!(
        found,
        "tick 1: block of the cell (3, 1, -2) of land is stone, should be dirt"
    );
    let found = difference(Parts {
        usual_light: true,
        ..Parts::default()
    });
    assert!(found.starts_with("tick 1: "), "{found}");
    assert!(found.contains("light of the cell"), "{found}");
}

#[test]
fn parts_are_checked_while_they_work() {
    let found = Mismatches::default();
    let blocks = quasar_voxel_world::live::BlockSet::from_toml(old::BLOCKS).unwrap();
    let blocks = Arc::new(blocks);
    let setup = VoxelSetup::new(blocks.clone())
        .with_source(OldGround {
            mistake: Some(IVec3::new(3, 1, -2)),
        })
        .check_source(OldGround::default(), &found)
        .with_light(OldLight)
        .check_light(OldLight, &found)
        .check_mesher(BlockMesher, &found);
    let config = quasar_voxel_world::live::VoxelsConfig {
        height: old::HEIGHT as u32,
        ..Default::default()
    };
    let mut voxels = Voxels::new(setup, config);
    voxels.set_viewers(&[quasar_voxel_world::live::Viewer::new(Vec3::ZERO, 2)]);
    let reader = voxels.feed().subscribe();
    voxels.settle();
    assert!(!reader.take().is_empty());
    let all: Vec<String> = found.all().iter().map(ToString::to_string).collect();
    let cell = IVec3::new(3, 1, -2);
    assert_eq!(
        all,
        [format!("block of the cell {cell} is stone, should be dirt")]
    );

    found.take();
    let _ = Voxels::new(
        VoxelSetup::new(blocks).check_light(OldLight, &found),
        Default::default(),
    );
    let all: Vec<String> = found.all().iter().map(ToString::to_string).collect();
    let line = "what full sky light from above loses in water is Some(3), should be Some(5)";
    assert!(all.iter().any(|l| l == line), "{all:#?}");
}

#[test]
fn a_save_format_of_its_own_brings_everything_back() {
    let usual = game(Parts {
        usual_files: true,
        ..Parts::default()
    });
    let own = game(Parts::default());
    let files = own._folder.path().join("saves");
    let mut both = SideBySide::new(usual.app, own.app, Compared::new());
    let result = both.run_with(TICKS, |tick, app| {
        let world = app.world_mut();
        match tick {
            2 => world.resource_mut::<Saves>().start("one", "One"),
            12 | 30 | 45 => saves::save_now(world).unwrap(),
            32 | 50 => saves::load_now(world, "one").unwrap(),
            _ => {}
        }
    });
    if let Err(e) = result {
        panic!("{e}");
    }
    let mut names = Vec::new();
    let mut folders = vec![files];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
            } else {
                names.push(path.file_name().unwrap().to_string_lossy().into_owned());
            }
        }
    }
    let has = |name: &str| names.iter().any(|n| n == name);
    assert!(
        has("world.json.reversed") && !has("world.json"),
        "{names:?}"
    );
    assert!(names.iter().any(|n| n.ends_with(".old")), "{names:?}");
}

/// The fox of the player at this computer.
fn walk(mut mine: Query<&mut Walk, With<Mine>>, clock: Res<quasar_runtime::Clock>) {
    for mut walk in &mut mine {
        walk.0 = if clock.tick() % 20 < 12 { 0.25 } else { 0.0 };
    }
}

fn go(mut players: Query<(&Walk, &mut Transform), Without<Replica>>) {
    for (walk, mut at) in &mut players {
        at.translation.x += walk.0;
    }
}

#[derive(Component, Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct Walk(f32);

fn shared_game(format: Arc<dyn NetFormat>) -> App {
    let mut app = App::new();
    app.add_plugins((
        ComponentsPlugin::default(),
        ScenesPlugin::new("nowhere"),
        MultiplayerPlugin {
            format,
            ..MultiplayerPlugin::default()
        },
    ))
    .register_component::<Walk>()
    .add_player_input::<Walk>()
    .add_systems(FixedTick, (walk, go).chain());
    let yard = Scene::builder("yard")
        .node("player", |n| {
            n.component("Transform", json!({}))
                .component("Walk", json!(0.0))
                .component("EachPlayer", json!({"apart": 2.0}))
        })
        .node("ball", |n| {
            n.component("Transform", json!({"translation": [5.0, 0.0, 0.0]}))
                .component("Shared", json!({}))
        })
        .build();
    let mut scenes = app.world_mut().resource_mut::<Scenes>();
    scenes.define("yard", yard);
    app
}

/// A host and a guest, one of each for both formats.
#[test]
fn a_network_format_of_its_own_says_the_same() {
    let make = |format: Arc<dyn NetFormat>| {
        let network = MemoryNetwork::new(LinkConditions::default(), 3);
        let mut host = shared_game(format.clone());
        host.world_mut().resource_mut::<Scenes>().open("yard");
        host.run_ticks(3);
        let line = AnyTransport::new(network.endpoint());
        host.world_mut().resource_mut::<Multiplayer>().host_on(line);
        let mut guest = shared_game(format);
        let line = AnyTransport::new(network.endpoint());
        let mut multiplayer = guest.world_mut().resource_mut::<Multiplayer>();
        multiplayer.join_on(line, AnyAddr::Number(0));
        (network, [host, guest])
    };
    let mut usual = make(Arc::new(wire::Checked(wire::UsualMessages)));
    let mut own = make(Arc::new(wire::Checked(OldPackets)));
    let mut compared = Compared::new();
    let mut walked = 0.0f32;
    for tick in 1..=200 {
        for (network, apps) in [&mut usual, &mut own] {
            network.step();
            for app in apps {
                let step = app.world().resource::<quasar_runtime::Clock>();
                let step = step.step_duration();
                app.frame(step);
            }
        }
        for (usual, own) in usual.1.iter_mut().zip(&mut own.1) {
            let expected = compared.look(usual.world_mut());
            let found = compared.look(own.world_mut());
            assert_eq!(expected.compare(&found), [], "tick {tick}");
        }
        let guest = own.1[1].world_mut();
        let mut players = guest.query_filtered::<&Transform, With<EachPlayer>>();
        for at in players.iter(guest) {
            walked = walked.max(at.translation.x);
        }
    }
    let guest = own.1[1].world_mut();
    let mut players = guest.query_filtered::<Entity, With<EachPlayer>>();
    assert_eq!(players.iter(guest).count(), 2);
    assert!(walked > 5.0, "{walked}");
}

/// Things without a name of their own are counted.
#[test]
fn what_isnt_there_is_said() {
    let make = |foxes: usize| {
        let mut app = App::new();
        app.add_plugins(ComponentsPlugin::default());
        for _ in 0..foxes {
            app.world_mut()
                .spawn((Name::new("fox"), Transform::default()));
        }
        app
    };
    let mut both = SideBySide::new(make(2), make(1), Compared::new());
    let wrong = both.run(3).unwrap_err();
    let line = "tick 1: fox #2 is not there, should be there";
    assert_eq!(wrong.to_string(), line);
}
