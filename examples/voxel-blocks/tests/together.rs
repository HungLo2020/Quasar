//! Two players in one world, over a line that is slow and loses some of
//! what is said.
use quasar_components::ui::{UiAction, UiActionKind};
use quasar_components::{Elsewhere, InLevel, Levels, Mine, Owner, PlayerId, Transform};
use quasar_ecs::prelude::*;
use quasar_ecs::system::RunSystemOnce;
use quasar_math::{IVec3, Vec3};
use quasar_net::{AnyAddr, AnyTransport, LinkConditions, MemoryNetwork};
use quasar_runtime::prelude::{NextState, State};
use quasar_runtime::{App, VirtualInput};
use quasar_systems::multiplayer::Multiplayer;
use quasar_systems::voxel::{VoxelLoading, VoxelWorld, Voxels};
use std::time::Duration;
use voxel_blocks::creatures::Creature;
use voxel_blocks::game::{Night, VoxelBlocks};
use voxel_blocks::menu::Screen;
use voxel_blocks::settings::Settings;
use voxel_blocks::world::{Player, Rules};

fn settings() -> Settings {
    Settings {
        radius: 4,
        workers: 2,
        creatures: Some(4),
        saves: Some(std::env::temp_dir().join("voxel-blocks-together-none")),
        ..Settings::default()
    }
}

fn app(settings: Settings) -> App {
    let game = VoxelBlocks::new(settings).unwrap().unseen();
    let mut app = game.app().unwrap();
    app.insert_resource(VoxelLoading::Wait);
    app.startup();
    app
}

fn frame(app: &mut App) {
    VirtualInput::fill(app.world_mut());
    app.frame(Duration::from_micros(16_667));
}

fn screen(app: &App) -> Screen {
    *app.world().resource::<State<Screen>>().get()
}

fn press(app: &mut App, command: &str) {
    let command = command.parse().unwrap();
    let mut input = app.world_mut().get_resource_or_init::<VirtualInput>();
    input.apply(&command);
}

/// The place and level of a player.
fn player(app: &mut App, number: u32) -> (Vec3, String) {
    let look = move |all: Query<(&Owner, &Transform, &InLevel)>, levels: Levels| {
        let found = all.iter().find(|(o, ..)| o.0 == PlayerId(number));
        found.map(|(_, at, level)| (at.translation, levels.name(*level).to_owned()))
    };
    let found = app.world_mut().run_system_once(look).unwrap();
    found.unwrap_or_else(|| panic!("no player {number}"))
}

/// The blocks around a cell of the main world, light included.
fn blocks(app: &mut App, around: IVec3) -> Vec<u16> {
    let world = app.world_mut();
    let mut all = world.query::<(&Voxels, &Rules, &InLevel)>();
    let (voxels, rules, _) = all
        .iter(world)
        .find(|(.., l)| **l == InLevel::MAIN)
        .unwrap();
    let volume = voxels.volume();
    let mut found = Vec::new();
    for i in 0..17 * 17 * 17 {
        let cell = around + IVec3::new(i % 17, i / 17 % 17, i / 289) - IVec3::splat(8);
        found.push(volume.get(rules.ch.block, cell));
        found.push(volume.get(rules.ch.block_light, cell).into());
        found.push(volume.get(rules.ch.sky_light, cell).into());
    }
    found
}

struct Two {
    line: MemoryNetwork,
    host: App,
    guest: App,
}

impl Two {
    fn new(host: App) -> Self {
        let conditions = LinkConditions {
            latency: 4,
            jitter: 2,
            loss: 0.05,
            duplicate: 0.0,
        };
        let line = MemoryNetwork::new(conditions, 9);
        let mut two = Self {
            line: line.clone(),
            host,
            guest: app(Settings {
                menu: true,
                ..settings()
            }),
        };
        let mut host = two.host.world_mut().resource_mut::<Multiplayer>();
        host.host_on(AnyTransport::new(line.endpoint()));
        let mut guest = two.guest.world_mut().resource_mut::<Multiplayer>();
        guest.join_on(AnyTransport::new(line.endpoint()), AnyAddr::Number(0));
        let mut next = two.guest.world_mut().resource_mut::<NextState<Screen>>();
        next.set(Screen::Loading);
        two
    }

    fn step(&mut self, ticks: u32) {
        for _ in 0..ticks {
            self.line.step();
            frame(&mut self.host);
            frame(&mut self.guest);
        }
    }

    fn until(&mut self, what: &str, done: impl Fn(&mut Self) -> bool) {
        for _ in 0..900 {
            if done(self) {
                return;
            }
            self.step(1);
        }
        panic!("not yet {what}");
    }
}

#[test]
fn a_friend_joins_and_builds() {
    let mut host = app(settings());
    // The host has built something before anyone came.
    for _ in 0..60 {
        frame(&mut host);
    }
    press(&mut host, "motion 0 400");
    frame(&mut host);
    press(&mut host, "click Left");
    for _ in 0..3 {
        frame(&mut host);
    }
    let mut two = Two::new(host);
    two.until("in the game", |t| screen(&t.guest) == Screen::Playing);
    two.step(60);
    let around = player(&mut two.host, 1).0.as_ivec3();
    assert_eq!(
        blocks(&mut two.host, around),
        blocks(&mut two.guest, around)
    );
    let edited = |app: &mut App| {
        let world = app.world_mut();
        let mut all = world.query::<&Voxels>();
        let all = all.iter(world).map(|v| v.volume().edited_chunks().len());
        all.sum::<usize>()
    };
    assert!(edited(&mut two.guest) > 0);

    // Both are at the same places everywhere, and only one is ours.
    for number in [1, 2] {
        let [there, here] = [&mut two.host, &mut two.guest].map(|a| player(a, number));
        assert!(there.0.distance(here.0) < 0.1, "{there:?} {here:?}");
    }
    let count = |app: &mut App| {
        let world = app.world_mut();
        let mine = world.query_filtered::<(), With<Mine>>().iter(world).count();
        let others = world
            .query_filtered::<(), (With<Owner>, With<Elsewhere>)>()
            .iter(world)
            .count();
        (mine, others)
    };
    assert_eq!(count(&mut two.host), (1, 1));
    assert_eq!(count(&mut two.guest), (1, 1));
    let creatures = |app: &mut App| {
        let world = app.world_mut();
        world.query::<&Creature>().iter(world).count()
    };
    assert!(creatures(&mut two.host) > 0);
    assert_eq!(creatures(&mut two.host), creatures(&mut two.guest));

    // The guest walks away, and digs and builds there.
    let start = player(&mut two.guest, 2).0;
    press(&mut two.guest, "press KeyW");
    press(&mut two.guest, "press Space");
    two.step(150);
    press(&mut two.guest, "release KeyW");
    press(&mut two.guest, "release Space");
    two.step(60);
    let [there, here] = [&mut two.host, &mut two.guest].map(|a| player(a, 2).0);
    assert!(there.distance(start) > 5.0, "{there} {start}");
    assert!(there.distance(here) < 0.1, "{there} {here}");
    let before = blocks(&mut two.host, there.as_ivec3());
    press(&mut two.guest, "motion 0 500");
    two.step(5);
    press(&mut two.guest, "click Left");
    two.step(40);
    let after = blocks(&mut two.host, there.as_ivec3());
    assert_ne!(before, after, "dug");
    assert_eq!(after, blocks(&mut two.guest, there.as_ivec3()));
    press(&mut two.guest, "tap Digit4");
    two.step(5);
    press(&mut two.guest, "click Right");
    two.step(40);
    let built = blocks(&mut two.host, there.as_ivec3());
    assert_eq!(built, blocks(&mut two.guest, there.as_ivec3()));

    // It gets dark for both.
    press(&mut two.guest, "tap KeyN");
    two.step(30);
    let mut brightness = Vec::new();
    for app in [&mut two.host, &mut two.guest] {
        assert!(app.world().resource::<Night>().0);
        let world = app.world_mut();
        let mut all = world.query::<(&VoxelWorld, &InLevel)>();
        let main = all.iter(world).find(|(_, l)| **l == InLevel::MAIN);
        brightness.push(main.unwrap().0.sky_brightness);
    }
    assert!(brightness[0] < 0.5 && brightness[0] == brightness[1]);
    press(&mut two.host, "tap KeyN");
    two.step(30);
    let bright = |app: &mut App| {
        let world = app.world_mut();
        let mut all = world.query::<(&VoxelWorld, &InLevel)>();
        let main = all.iter(world).find(|(_, l)| **l == InLevel::MAIN);
        main.unwrap().0.sky_brightness
    };
    assert_eq!(bright(&mut two.host), 1.0);
    assert_eq!(bright(&mut two.guest), 1.0);

    // Through the gate, while the host stays.
    let world = two.host.world_mut();
    let mut gates = world.query::<(&voxel_blocks::creatures::Gate, &Transform)>();
    let gate = gates.iter(world).find(|(g, _)| g.to == "deep").unwrap();
    let gate = gate.1.translation;
    let mut players = world.query::<(&Owner, &mut Player, &mut Transform)>();
    for (owner, mut player, mut at) in players.iter_mut(world) {
        if owner.0 == PlayerId(2) {
            at.translation = gate;
            player.velocity = Vec3::ZERO;
        }
    }
    two.step(120);
    assert_eq!(player(&mut two.host, 2).1, "deep");
    let [there, here] = [&mut two.host, &mut two.guest].map(|a| player(a, 2));
    assert_eq!(here.1, "deep");
    assert!(there.0.distance(here.0) < 0.1, "{there:?} {here:?}");
    assert_eq!(player(&mut two.host, 1).1, "");

    // The host goes home, and so does the guest.
    press(&mut two.host, "tap Escape");
    two.step(5);
    let world = two.host.world_mut();
    let entity = world.spawn_empty().id();
    world.write_message(UiAction {
        entity,
        action: "leave".into(),
        kind: UiActionKind::Clicked,
    });
    two.until("home", |t| {
        screen(&t.host) == Screen::Menu && screen(&t.guest) == Screen::Menu
    });
}

/// A server where nobody plays keeps the land around those who join.
#[test]
fn a_server_without_a_player() {
    let mut host = app(settings());
    frame(&mut host);
    let mut two = Two::new(host);
    let mut server = two.host.world_mut().resource_mut::<Multiplayer>();
    server.without_me();
    two.until("in the game", |t| screen(&t.guest) == Screen::Playing);
    two.step(120);
    let [there, here] = [&mut two.host, &mut two.guest].map(|a| player(a, 2).0);
    assert!(there.distance(here) < 0.1, "{there} {here}");
    let around = there.as_ivec3();
    assert_eq!(
        blocks(&mut two.host, around),
        blocks(&mut two.guest, around)
    );
    let world = two.host.world_mut();
    let players = world.query::<&Player>().iter(world).count();
    assert_eq!(players, 1);
}
