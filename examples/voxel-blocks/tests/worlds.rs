//! From the menu into a world and back, saved worlds, creatures and the
//! gates to the second dimension.
use quasar_components::ui::{UiAction, UiActionKind, UiButton, UiTextBox};
use quasar_components::{Dice, InLevel, Kind, Levels, Resting, Transform};
use quasar_ecs::prelude::*;
use quasar_ecs::query::Allow;
use quasar_ecs::system::RunSystemOnce;
use quasar_math::{IVec3, Vec3};
use quasar_runtime::prelude::State;
use quasar_runtime::{App, VirtualInput};
use quasar_systems::saves::Saves;
use quasar_systems::voxel::{VoxelLoading, Voxels};
use quasar_voxel::EditBatch;
use std::path::{Path, PathBuf};
use std::time::Duration;
use voxel_blocks::creatures::{Creature, Gate, census};
use voxel_blocks::game::{Home, VoxelBlocks};
use voxel_blocks::menu::Screen;
use voxel_blocks::session::Session;
use voxel_blocks::settings::Settings;
use voxel_blocks::world::{Input, Player};

/// A folder of its own for each test.
fn folder(name: &str) -> PathBuf {
    let folder = std::env::temp_dir().join(format!("voxel-blocks-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    folder
}

fn settings(saves: &Path) -> Settings {
    Settings {
        saves: Some(saves.to_owned()),
        creatures: Some(4),
        radius: 5,
        workers: 2,
        ..Settings::default()
    }
}

fn frames(app: &mut App, n: usize) {
    for _ in 0..n {
        VirtualInput::fill(app.world_mut());
        app.frame(Duration::from_micros(16_667));
    }
}

fn screen(app: &App) -> Screen {
    *app.world().resource::<State<Screen>>().get()
}

fn wait_for(app: &mut App, wanted: Screen) {
    for _ in 0..2000 {
        if screen(app) == wanted {
            return;
        }
        frames(app, 1);
        // Files are written in the background.
        std::thread::sleep(Duration::from_millis(1));
    }
    panic!("still {:?} instead of {wanted:?}", screen(app));
}

/// Clicks the button that does `action`.
fn click(app: &mut App, action: &str) {
    let world = app.world_mut();
    let mut buttons = world.query::<(Entity, &UiButton)>();
    let found = buttons.iter(world).find(|(_, b)| b.action == action);
    let (entity, _) = found.unwrap_or_else(|| panic!("no button for {action}"));
    world.write_message(UiAction {
        entity,
        action: action.into(),
        kind: UiActionKind::Clicked,
    });
    frames(app, 2);
}

fn tap_escape(app: &mut App) {
    let escape = "tap Escape".parse().unwrap();
    app.world_mut()
        .resource_mut::<VirtualInput>()
        .apply(&escape);
    frames(app, 2);
}

/// What there is, by the names of the components.
fn entities(app: &mut App) -> usize {
    let world = app.world_mut();
    world
        .query_filtered::<(), Or<(With<Transform>, With<UiButton>, With<Voxels>)>>()
        .iter(world)
        .count()
}

fn place(app: &mut App) -> (Vec3, String) {
    let look = |players: Query<(&Transform, &InLevel), With<Player>>, levels: Levels| {
        let (at, level) = players.single().unwrap();
        (at.translation, levels.name(*level).to_owned())
    };
    app.world_mut().run_system_once(look).unwrap()
}

#[test]
fn from_the_menu_into_a_world_and_back_leaves_nothing_behind() {
    let saves = folder("menu");
    let mut wanted = settings(&saves);
    wanted.menu = true;
    let game = VoxelBlocks::new(wanted).unwrap().unseen();
    let mut app = game.app().unwrap();
    app.init_resource::<VirtualInput>()
        .insert_resource(VoxelLoading::Wait);
    frames(&mut app, 3);
    assert_eq!(screen(&app), Screen::Menu);
    let before = entities(&mut app);

    let world = app.world_mut();
    for (name, mut text) in world.query::<(&Name, &mut UiTextBox)>().iter_mut(world) {
        text.text = match name.as_str() {
            "name" => "My island".into(),
            _ => "77".into(),
        };
    }
    click(&mut app, "create");
    assert_ne!(screen(&app), Screen::Menu);
    wait_for(&mut app, Screen::Playing);
    frames(&mut app, 60);
    assert!(app.world().contains_resource::<Home>());
    let world = app.world_mut();
    let mut worlds = world.query::<&quasar_components::voxel::VoxelWorld>();
    assert!(worlds.iter(world).all(|w| w.seed == 77));

    // Nothing moves while it is paused.
    tap_escape(&mut app);
    assert_eq!(screen(&app), Screen::Paused);
    let creatures = |app: &mut App| -> Vec<Transform> {
        let world = app.world_mut();
        let mut all = world.query_filtered::<&Transform, With<Creature>>();
        all.iter(world).copied().collect()
    };
    let (there, still) = (place(&mut app), creatures(&mut app));
    assert!(!still.is_empty());
    frames(&mut app, 30);
    assert_eq!(creatures(&mut app), still);
    tap_escape(&mut app);
    assert_eq!(screen(&app), Screen::Playing);
    frames(&mut app, 30);
    assert_ne!(creatures(&mut app), still);
    assert_eq!(place(&mut app).1, there.1);

    // Leaving saves it.
    tap_escape(&mut app);
    let (there, still) = (place(&mut app), creatures(&mut app));
    click(&mut app, "leave");
    wait_for(&mut app, Screen::Menu);
    frames(&mut app, 3);
    let list = app.world().resource::<Saves>().list();
    let names: Vec<&str> = list.iter().map(|s| s.info.name.as_str()).collect();
    assert_eq!(names, ["My island"]);
    assert!(!app.world().contains_resource::<Home>());
    // One more row in the list, with three buttons.
    assert_eq!(entities(&mut app), before + 3);
    assert_eq!(census(app.world_mut()).0, 0);

    // And it is as it was.
    click(&mut app, &format!("play {}", list[0].slot));
    wait_for(&mut app, Screen::Playing);
    tap_escape(&mut app);
    let near = |a: Vec3, b: Vec3| (a - b).length() < 0.2;
    assert!(near(place(&mut app).0, there.0));
    let again = creatures(&mut app);
    assert_eq!(again.len(), still.len());
    for c in &still {
        assert!(again.iter().any(|a| near(a.translation, c.translation)));
    }
    let (awake, asleep, born) = census(app.world_mut());
    assert_eq!((awake + asleep) as u64, born);

    // Deleting asks first.
    click(&mut app, "leave");
    wait_for(&mut app, Screen::Menu);
    frames(&mut app, 2);
    let slot = list[0].slot.clone();
    click(&mut app, &format!("copy {slot}"));
    assert_eq!(app.world().resource::<Saves>().list().len(), 2);
    click(&mut app, &format!("delete {slot}"));
    assert_eq!(app.world().resource::<Saves>().list().len(), 2);
    click(&mut app, &format!("really {slot}"));
    let list = app.world().resource::<Saves>().list();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].info.name, "My island (copy)");
    std::fs::remove_dir_all(saves).unwrap();
}

/// Where the gate of a level is that leads to `to`.
fn gate(app: &mut App, to: &str) -> Vec3 {
    let world = app.world_mut();
    let mut gates = world.query_filtered::<(&Gate, &Transform), Allow<Resting>>();
    let found = gates.iter(world).find(|(gate, _)| gate.to == to);
    found.expect("a gate").1.translation
}

#[test]
fn a_gate_leads_to_the_deep_and_the_save_remembers() {
    let saves = folder("deep");
    let play = || {
        let mut settings = settings(&saves);
        settings.world = Some("both".into());
        Session::of(settings)
    };
    let mut game = play();
    let block = game.rules.content.hotbar[0];
    let cell = IVec3::new(20, 60, 20);
    let build = |game: &mut Session, cell: IVec3| {
        let mut batch = EditBatch::new();
        batch.set(game.rules.ch.block, cell, block);
        game.apply(&batch);
    };
    build(&mut game, cell);
    let walk = |game: &mut Session, to: &str| {
        // Straight into the gate.
        let at = gate(&mut game.app, to) - Vec3::Y * 1.3;
        game.move_player(|_, place| *place = at + Vec3::Z * 1.5);
        for _ in 0..90 {
            let turn = game.player().yaw;
            game.update(Input {
                forward: 1.0,
                look: [-turn, 0.0],
                ..Input::default()
            });
        }
        // The land over there is loaded in the meantime.
        game.settle();
        for _ in 0..30 {
            game.update(Input::default());
        }
    };
    assert_eq!(place(&mut game.app).1, "");
    walk(&mut game, "deep");
    assert_eq!(place(&mut game.app).1, "deep");
    // The Deep has blocks of its own.
    let here = place(&mut game.app).0.floor().as_ivec3();
    assert!(game.is_solid(here - IVec3::Y), "stands at {here}");
    let below = IVec3::new(8, 62, 8);
    build(&mut game, below);
    let (hash, there) = (game.state_hash(), place(&mut game.app));
    let count = census(game.app.world_mut());
    assert_eq!((count.0 + count.1) as u64, count.2);
    assert!(count.2 > 0);
    quasar_systems::saves::save_now(game.app.world_mut()).unwrap();
    drop(game);

    let mut game = play();
    assert_eq!(place(&mut game.app), there);
    assert_eq!(game.state_hash(), hash);
    assert_eq!(census(game.app.world_mut()).2, count.2);
    walk(&mut game, "");
    assert_eq!(place(&mut game.app).1, "");
    assert_eq!(game.volume().get(game.rules.ch.block, cell), block);
    assert_ne!(game.volume().get(game.rules.ch.block, below), block);
    let count = census(game.app.world_mut());
    assert_eq!((count.0 + count.1) as u64, count.2);
    std::fs::remove_dir_all(saves).unwrap();
}

#[test]
fn a_creature_wanders_through_a_gate_by_itself() {
    let mut game = Session::of(Settings {
        radius: 4,
        workers: 2,
        ..Settings::default()
    });
    let at = gate(&mut game.app, "deep");
    let start = Transform {
        translation: at + Vec3::Z * 2.0,
        scale: Vec3::splat(0.6),
        ..Transform::default()
    };
    let sheep = (Kind::new("sheep"), Dice::new(5), start);
    let creature = game.app.world_mut().spawn(sheep).id();
    for _ in 0..120 {
        game.advance();
    }
    let look = move |all: Query<&InLevel, Allow<Resting>>, levels: Levels| {
        levels.name(*all.get(creature).unwrap()).to_owned()
    };
    let level = game.app.world_mut().run_system_once(look).unwrap();
    assert_eq!(level, "deep");
    // Nobody has been there, so nothing there moves or is loaded.
    let world = game.app.world_mut();
    assert_eq!(world.query::<&Voxels>().iter(world).count(), 1);
}
