//! Games of several players, over a network that loses things.
use quasar_components::voxel::{VoxelViewer, VoxelWorld};
use quasar_components::{
    Camera, ComponentsPlugin, InLevel, Level, Persistent, TileMap, Transform, physics::Velocity,
};
use quasar_ecs::prelude::*;
use quasar_math::{IVec3, Quat, Vec3};
use quasar_net::{LinkConditions, MemoryNetwork};
use quasar_reflect::ReflectExt;
use quasar_replicate::{Client, EndpointConfig};
use quasar_runtime::{App, Clock, FixedTick, Role};
use quasar_scene::Scene;
use quasar_scene::ecs::SceneId;
use quasar_systems::multiplayer::*;
use quasar_systems::physics::{Body, Character, CharacterState, PhysicsPlugin, PhysicsSettings};
use quasar_systems::saves::{Saves, SavesPlugin};
use quasar_systems::scenes::{Scenes, ScenesPlugin};
use quasar_systems::tilemap::{TileGrid, TileMapPlugin};
use quasar_systems::voxel::{VoxelPlugin, Voxels};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

#[derive(Component, Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct Steering {
    x: f32,
    z: f32,
}

#[derive(Component, Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct Health(u32);

/// Nobody is told.
#[derive(Component, Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct Secret(u32);

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
struct Say {
    text: String,
}

#[derive(Message, Serialize, Deserialize, Clone, Debug, PartialEq)]
struct Heard {
    by: PlayerId,
    text: String,
}

#[derive(Resource, Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct Score(u32);

/// All messages that were heard.
#[derive(Resource, Default)]
struct Log(Vec<Heard>);

/// What the player at this computer presses.
#[derive(Resource, Default)]
struct Keys(Steering);

const SPEED: f32 = 0.1;

fn steer(keys: Res<Keys>, mut mine: Query<&mut Steering, With<Mine>>) {
    for mut steering in &mut mine {
        *steering = keys.0.clone();
    }
}

fn walk(mut players: Query<(&Steering, &mut Transform), Without<Replica>>) {
    for (steering, mut at) in &mut players {
        if *steering != Steering::default() {
            at.translation += Vec3::new(steering.x, 0.0, steering.z) * SPEED;
        }
    }
}

fn chat(mut asked: MessageReader<Asked<Say>>, mut tell: Tell<Heard>) {
    for Asked { by, what } in asked.read() {
        tell.everyone(Heard {
            by: *by,
            text: what.text.clone(),
        });
    }
}

fn hear(mut heard: MessageReader<Heard>, mut log: ResMut<Log>) {
    log.0.extend(heard.read().cloned());
}

fn at(x: f32, y: f32, z: f32) -> Value {
    json!({"translation": [x, y, z]})
}

fn town() -> Scene {
    Scene::builder("town")
        .node("player", |n| {
            n.component("Transform", at(0.0, 0.0, 0.0))
                .component("Steering", json!({"x": 0.0, "z": 0.0}))
                .component("Health", json!(10))
                .component("EachPlayer", json!({"apart": 2.0}))
        })
        .node("eyes", |n| {
            n.parent("player")
                .component("Transform", at(0.0, 1.5, 0.0))
                .component("Camera", json!({}))
        })
        .node("door", |n| {
            n.component("Transform", at(5.0, 0.0, 0.0))
                .component("Health", json!(3))
                .component("Secret", json!(42))
                .component("Shared", json!({"except": ["Secret"]}))
        })
        .node("handle", |n| {
            n.parent("door").component("Transform", at(0.5, 1.0, 0.0))
        })
        .node("tree", |n| n.component("Transform", at(-5.0, 0.0, 0.0)))
        .build()
}

fn menu() -> Scene {
    Scene::builder("menu")
        .node("title", |n| n.component("Transform", at(0.0, 0.0, 0.0)))
        .build()
}

fn game() -> App {
    game_with(MultiplayerPlugin::default())
}

fn game_with(multiplayer: MultiplayerPlugin) -> App {
    let mut app = App::new();
    app.add_plugins((ComponentsPlugin, ScenesPlugin::new("nowhere"), multiplayer));
    app.register_component::<Health>()
        .register_component::<Secret>()
        .add_player_input::<Steering>()
        .add_request::<Say>()
        .add_notice::<Heard>()
        .share_resource::<Score>()
        .init_resource::<Score>()
        .init_resource::<Log>()
        .init_resource::<Keys>()
        .add_systems(FixedTick, (steer, walk, chat.run_if(decides), hear).chain());
    let mut scenes = app.world_mut().resource_mut::<Scenes>();
    scenes.define("town", town());
    scenes.define("menu", menu());
    app
}

/// Frames of one tick each.
fn step(app: &mut App, ticks: u32) {
    for _ in 0..ticks {
        let tick = app.world().resource::<Clock>().step_duration();
        app.frame(tick);
    }
}

/// A host and those who join it.
struct Party {
    network: MemoryNetwork,
    apps: Vec<App>,
}

/// A bad line: 5 to 8 ticks there and as many back, one in ten is lost.
const BAD: LinkConditions = LinkConditions {
    latency: 5,
    jitter: 3,
    loss: 0.1,
    duplicate: 0.05,
};

impl Party {
    fn new(conditions: LinkConditions, mut host: App) -> Self {
        let network = MemoryNetwork::new(conditions, 7);
        let line = AnyTransport::new(network.endpoint());
        let mut m = host.world_mut().resource_mut::<Multiplayer>();
        m.name = "host".into();
        m.host_on(line);
        Self {
            network,
            apps: vec![host],
        }
    }

    fn join(&mut self, name: &str, mut app: App) -> usize {
        let line = AnyTransport::new(self.network.endpoint());
        let mut m = app.world_mut().resource_mut::<Multiplayer>();
        m.name = name.into();
        m.join_on(line, AnyAddr::Number(0));
        self.apps.push(app);
        self.apps.len() - 1
    }

    fn run(&mut self, ticks: u32) {
        for _ in 0..ticks {
            self.network.step();
            for app in &mut self.apps {
                step(app, 1);
            }
        }
    }

    /// Runs until everyone is there.
    fn arrive(&mut self) {
        for _ in 0..600 {
            self.run(1);
            let joining = |a: &App| a.world().resource::<Multiplayer>().is_joining();
            if !self.apps.iter().any(joining) {
                return;
            }
        }
        panic!("someone never arrived");
    }

    fn world(&mut self, i: usize) -> &mut World {
        self.apps[i].world_mut()
    }

    #[track_caller]
    fn player(&mut self, i: usize, player: u32) -> Entity {
        find_player(self.world(i), player).expect("the player is there")
    }

    #[track_caller]
    fn place(&mut self, i: usize, player: u32) -> Vec3 {
        let entity = self.player(i, player);
        self.world(i).get::<Transform>(entity).unwrap().translation
    }

    fn press(&mut self, i: usize, x: f32, z: f32) {
        self.world(i).resource_mut::<Keys>().0 = Steering { x, z };
    }
}

fn find_player(world: &mut World, player: u32) -> Option<Entity> {
    let mut all = world.query_filtered::<(Entity, &Owner), With<EachPlayer>>();
    let mut all = all.iter(world).filter(|(_, o)| o.0.0 == player);
    let first = all.next().map(|(e, _)| e);
    assert!(all.next().is_none(), "two of player {player}");
    first
}

fn node(world: &mut World, id: &str) -> Option<Entity> {
    let mut all = world.query::<(Entity, &SceneId)>();
    let mut all = all.iter(world);
    all.find(|(_, n)| n.0 == id).map(|(e, _)| e)
}

fn open(mut app: App, scene: &str) -> App {
    app.world_mut().resource_mut::<Scenes>().open(scene);
    step(&mut app, 3);
    app
}

#[test]
fn everyone_sees_the_same_and_moves_at_once() {
    let mut party = Party::new(BAD, open(game(), "town"));
    // One comes from the menu.
    let ann = party.join("ann", open(game(), "menu"));
    party.arrive();
    let bob = party.join("bob", game());
    party.arrive();
    party.run(60);
    let names: Vec<String> = party
        .world(0)
        .resource::<Multiplayer>()
        .players()
        .values()
        .cloned()
        .collect();
    assert_eq!(names[0], "host");
    assert_eq!(names.len(), 3);
    for i in 0..3 {
        let world = party.world(i);
        let m = world.resource::<Multiplayer>();
        assert_eq!(m.players().len(), 3);
        let me = m.me();
        assert_eq!(me.0, i as u32 + 1);
        let role = *world.resource::<Role>();
        assert_eq!(role, if i == 0 { Role::Listen } else { Role::Client });
        assert!(world.resource::<Scenes>().is_open("town"));
        assert!(node(world, "tree").is_some() && node(world, "title").is_none());
        let mut mine = world.query_filtered::<&Owner, (With<Mine>, Without<Replica>)>();
        assert_eq!(mine.iter(world).collect::<Vec<_>>(), [&Owner(me)]);
        // Everyone looks through their own eyes.
        let mut cameras = world.query_filtered::<Entity, (With<Camera>, Without<Elsewhere>)>();
        assert_eq!(cameras.iter(world).count(), 1);
        for (player, x) in [(1, 0.0), (2, 2.0), (3, 4.0)] {
            assert_eq!(
                party.place(i, player),
                Vec3::new(x, 0.0, 0.0),
                "{player} at {i}"
            );
        }
    }

    // Our own player moves in the same tick.
    let start = party.place(ann, 2);
    party.press(ann, 0.0, 1.0);
    party.run(1);
    assert!(party.place(ann, 2).z > start.z);
    assert_eq!(party.place(0, 2).z, start.z);
    let mut before = [party.place(bob, 2).z, party.place(ann, 2).z];
    for _ in 0..150 {
        party.run(1);
        let now = [party.place(bob, 2).z, party.place(ann, 2).z];
        for (now, before) in now.iter().zip(before) {
            // Smoothly, though the line is bad, and never back.
            assert!(
                (0.0..=SPEED * 1.6).contains(&(now - before)),
                "{before} to {now}"
            );
        }
        before = now;
    }
    party.press(ann, 0.0, 0.0);
    party.run(90);
    let end = party.place(0, 2);
    assert!((end.z - 15.1).abs() < 0.5, "{end}");
    for i in 0..3 {
        assert!(
            (party.place(i, 2) - end).length() < 0.01,
            "{}",
            party.place(i, 2)
        );
    }
}

#[test]
fn the_host_knows_what_a_player_saw() {
    let mut party = Party::new(BAD, open(game(), "town"));
    let ann = party.join("ann", game());
    party.arrive();
    party.press(0, 1.0, 0.0);
    // Where the host's player was in each tick.
    let mut been = std::collections::BTreeMap::new();
    let mut run = |party: &mut Party| {
        party.run(1);
        let x = party.place(0, 1).x;
        let m = party.world(0).resource::<Multiplayer>();
        assert_eq!(m.seen_by(PlayerId::HOST), f64::from(m.tick()));
        been.insert(m.tick(), x);
        let seen = m.seen_by(PlayerId(2));
        let from = been.get(&(seen.floor() as u32)).copied();
        (from.map(|from| from + seen.fract() as f32 * SPEED), x)
    };
    for _ in 0..90 {
        run(&mut party);
    }
    party.press(ann, 0.0, 1.0);
    let on_her_screen = {
        run(&mut party);
        party.place(ann, 1).x
    };
    for _ in 0..40 {
        let (seen, now) = run(&mut party);
        let player = party.player(0, 2);
        if party.world(0).get::<Steering>(player).unwrap().z == 1.0 {
            let seen = seen.expect("it was long there");
            assert!(
                (seen - on_her_screen).abs() < 0.02,
                "{seen} {on_her_screen}"
            );
            assert!(now - seen > 8.0 * SPEED, "{now} is long after {seen}");
            return;
        }
    }
    panic!("the host never heard of it");
}

#[test]
fn what_the_host_changes_arrives_and_what_it_hides_does_not() {
    let mut party = Party::new(BAD, open(game(), "town"));
    // Things that changed or went before someone came.
    let world = party.world(0);
    let door = node(world, "door").unwrap();
    world.get_mut::<Health>(door).unwrap().0 = 2;
    world.get_mut::<Transform>(door).unwrap().translation.y = 7.0;
    world.resource_mut::<Score>().0 = 5;
    let ann = party.join("ann", game());
    party.arrive();
    party.run(40);
    let world = party.world(ann);
    let copy = node(world, "door").unwrap();
    assert_eq!(world.get::<Health>(copy), Some(&Health(2)));
    // The scene file is there for all, but that is not told.
    assert_eq!(world.get::<Secret>(copy), Some(&Secret(42)));
    assert_eq!(world.get::<Transform>(copy).unwrap().translation.y, 7.0);
    assert_eq!(world.resource::<Score>().0, 5);
    let handle = node(world, "handle").unwrap();
    assert_eq!(world.get::<ChildOf>(handle).unwrap().parent(), copy);

    // Now everything at once.
    let world = party.world(0);
    world.get_mut::<Health>(door).unwrap().0 = 1;
    world.get_mut::<Secret>(door).unwrap().0 = 43;
    world.entity_mut(door).insert(Name::new("the door"));
    let handle = node(world, "handle").unwrap();
    world.entity_mut(handle).despawn();
    let knob = world
        .spawn((Transform::from_xyz(0.2, 1.0, 0.0), Health(9), ChildOf(door)))
        .id();
    let wolf = world
        .spawn((
            Shared::default(),
            Transform::from_xyz(3.0, 0.0, 3.0),
            Health(4),
        ))
        .id();
    world.resource_mut::<Score>().0 = 6;
    party.run(60);
    let world = party.world(ann);
    assert_eq!(world.get::<Health>(copy), Some(&Health(1)));
    assert_eq!(world.get::<Secret>(copy), Some(&Secret(42)));
    assert_eq!(world.resource::<Score>().0, 6);
    assert!(node(world, "handle").is_none());
    let mut healths = world.query::<(&Health, &Transform, Option<&ChildOf>, Has<Replica>)>();
    let nine = healths.iter(world).find(|(h, ..)| h.0 == 9).unwrap();
    assert_eq!(
        (nine.1.translation.x, nine.2.unwrap().parent(), nine.3),
        (0.2, copy, true)
    );
    let four = healths.iter(world).find(|(h, ..)| h.0 == 4).unwrap();
    assert_eq!(
        (four.1.translation, four.3),
        (Vec3::new(3.0, 0.0, 3.0), true)
    );

    let world = party.world(0);
    world.entity_mut(knob).remove::<Health>();
    world.entity_mut(wolf).despawn();
    party.run(60);
    let world = party.world(ann);
    let mut healths = world.query::<&Health>();
    assert!(!healths.iter(world).any(|h| h.0 == 9 || h.0 == 4));
}

fn say(world: &mut World, text: &str) {
    let ask = |In(text): In<String>, mut ask: Ask<Say>| ask.send(Say { text });
    world.run_system_cached_with(ask, text.to_owned()).unwrap();
}

#[test]
fn asking_and_telling() {
    // Alone it works as well.
    let mut alone = open(game(), "town");
    say(alone.world_mut(), "hello?");
    step(&mut alone, 2);
    let heard = |by: u32, text: &str| Heard {
        by: PlayerId(by),
        text: text.into(),
    };
    assert_eq!(alone.world().resource::<Log>().0, [heard(1, "hello?")]);

    let mut party = Party::new(BAD, open(game(), "town"));
    let ann = party.join("ann", game());
    party.arrive();
    for i in 0..20 {
        say(party.world(ann), &i.to_string());
        party.run(1);
    }
    party.run(100);
    say(party.world(0), "and me");
    party.run(60);
    let mut all: Vec<Heard> = (0..20).map(|i| heard(2, &i.to_string())).collect();
    all.push(heard(1, "and me"));
    for i in [0, ann] {
        assert_eq!(party.world(i).resource::<Log>().0, all);
    }

    // On the way to another scene as well.
    party.world(0).resource_mut::<Scenes>().open("menu");
    for text in ["wait", "for", "me"] {
        say(party.world(ann), text);
        say(party.world(0), text);
        party.run(2);
    }
    party.run(60);
    for i in [0, ann] {
        let log = &party.world(i).resource::<Log>().0[all.len()..];
        for by in [1, 2] {
            let theirs = log.iter().filter(|h| h.by.0 == by);
            let theirs: Vec<_> = theirs.map(|h| h.text.as_str()).collect();
            assert_eq!(theirs, ["wait", "for", "me"], "of {by} at {i}");
        }
    }
}

#[test]
fn who_leaves_can_come_back_and_all_follow_the_host() {
    let mut party = Party::new(LinkConditions::default(), open(game(), "town"));
    let ann = party.join("ann", game());
    party.arrive();
    party.press(ann, 1.0, 0.0);
    party.run(20);
    party.press(ann, 0.0, 0.0);
    party.run(30);
    let there = party.player(0, 2);
    party.world(0).get_mut::<Health>(there).unwrap().0 = 6;
    let place = party.place(0, 2);
    assert!(place.x > 3.5);
    party.world(ann).resource_mut::<Multiplayer>().leave();
    party.run(30);
    let host = party.world(0);
    assert_eq!(host.resource::<Multiplayer>().players().len(), 1);
    assert_eq!(find_player(host, 2), None);
    assert_eq!(
        host.resource::<Remembered>().names().collect::<Vec<_>>(),
        ["ann"]
    );

    let ann = party.join("ann", game());
    party.arrive();
    party.run(30);
    let there = party.player(ann, 3);
    assert_eq!(party.world(ann).get::<Health>(there), Some(&Health(6)));
    assert!((party.place(ann, 3) - place).length() < 1e-3);

    // To another scene, and back.
    party.world(0).resource_mut::<Scenes>().open("menu");
    party.run(60);
    for i in [0, ann] {
        let world = party.world(i);
        assert!(node(world, "title").is_some() && node(world, "door").is_none());
        assert_eq!(find_player(world, 1), None);
    }
    party.world(0).resource_mut::<Scenes>().open("town");
    party.run(60);
    for i in [0, ann] {
        assert!(party.place(i, 1) == Vec3::ZERO && node(party.world(i), "door").is_some());
        assert_eq!(party.place(i, 3).x, 2.0, "a new one, at {i}");
    }

    // The host ends it, and plays on alone.
    party.world(0).resource_mut::<Multiplayer>().leave();
    party.run(60);
    let host = party.world(0);
    assert_eq!(*host.resource::<Role>(), Role::Standalone);
    assert!(find_player(host, 1).is_some() && find_player(host, 3).is_none());
    let world = party.world(ann);
    let m = world.resource::<Multiplayer>();
    assert!(
        m.is_alone() && m.problem() == Some("the host left"),
        "{:?}",
        m.problem()
    );
}

/// Names can be anything, so a game with a connection of its own goes by the
/// address.
#[test]
fn the_host_knows_where_players_play_from() {
    #[derive(Resource, Default)]
    struct News(Vec<(PlayerId, AnyAddr, bool)>);
    fn note(
        mut news: ResMut<News>,
        mut joined: MessageReader<PlayerJoined>,
        mut left: MessageReader<PlayerLeft>,
    ) {
        news.0
            .extend(joined.read().map(|j| (j.player, j.address, true)));
        news.0
            .extend(left.read().map(|l| (l.player, l.address, false)));
    }
    let mut host = open(game(), "town");
    host.init_resource::<News>().add_systems(FixedTick, note);
    let mut party = Party::new(LinkConditions::default(), host);
    let [ann, twin] = [1, 2].map(|_| party.join("ann", game()));
    party.arrive();
    party.run(5);
    let address = |i: usize| AnyAddr::Number(i as u64);
    let host = party.world(0);
    let m = host.resource::<Multiplayer>();
    let players = [ann, twin].map(|i| m.player_at(address(i)).unwrap());
    assert_ne!(players[0], players[1]);
    assert_eq!(m.address_of(players[1]), Some(address(twin)));
    assert_eq!(m.address_of(PlayerId::HOST), None);
    assert_eq!(m.player_at(address(9)), None);

    // The connection of one is over.
    host.resource_mut::<Multiplayer>().kick(players[1]);
    party.run(5);
    let host = party.world(0);
    assert_eq!(
        host.resource::<Multiplayer>().player_at(address(twin)),
        None
    );
    let mut news = std::mem::take(&mut host.resource_mut::<News>().0);
    news.sort();
    assert_eq!(
        news,
        [
            (players[0], address(ann), true),
            (players[1], address(twin), false),
            (players[1], address(twin), true),
        ]
    );
    let m = party.world(twin).resource::<Multiplayer>();
    assert_eq!(m.problem(), Some("sent away"));
    assert_eq!(m.player_at(address(0)), None, "only the host knows");
}

#[test]
fn a_computer_where_nobody_plays() {
    let mut party = Party::new(LinkConditions::default(), game());
    let mut m = party.world(0).resource_mut::<Multiplayer>();
    m.without_me();
    party.world(0).resource_mut::<Scenes>().open("town");
    party.run(3);
    assert_eq!(*party.world(0).resource::<Role>(), Role::Server);
    assert_eq!(find_player(party.world(0), 1), None);
    let ann = party.join("ann", game());
    party.arrive();
    party.press(ann, 1.0, 0.0);
    party.run(30);
    assert!(party.place(0, 2).x > 3.0);
    assert_eq!(find_player(party.world(ann), 1), None);
}

#[test]
fn a_server_has_a_place_for_one_more() {
    let network = MemoryNetwork::new(LinkConditions::default(), 1);
    let host = |without_me: bool| {
        let mut app = game();
        let mut m = app.world_mut().resource_mut::<Multiplayer>();
        m.settings.most = 2;
        m.host_on(AnyTransport::new(network.endpoint()));
        if without_me {
            m.without_me();
        }
        app
    };
    for (without_me, guests) in [(false, 1), (true, 2)] {
        let host = host(without_me);
        let at = if without_me { 4 } else { 0 };
        let mut party = Party {
            network: network.clone(),
            apps: vec![host],
        };
        for _ in 0..3 {
            let line = AnyTransport::new(network.endpoint());
            let mut app = game();
            let mut m = app.world_mut().resource_mut::<Multiplayer>();
            m.join_on(line, AnyAddr::Number(at));
            party.apps.push(app);
        }
        party.run(60);
        let is_in = |a: &&App| a.world().resource::<Multiplayer>().is_joined();
        assert_eq!(party.apps.iter().filter(is_in).count(), guests);
    }
}

#[test]
fn names_are_told_apart_and_everyone_keeps_their_own() {
    let mut party = Party::new(LinkConditions::default(), open(game(), "town"));
    // Nobody chose a name.
    let guests = [party.join("Player", game()), party.join("Player", game())];
    party.arrive();
    party.run(5);
    let m = party.world(guests[1]).resource::<Multiplayer>();
    let mut names: Vec<_> = m.players().values().cloned().collect();
    names.sort();
    assert_eq!(names, ["Player", "Player 2", "host"]);
    for (player, health) in [(2, 22), (3, 33)] {
        let there = party.player(0, player);
        party.world(0).get_mut::<Health>(there).unwrap().0 = health;
    }
    for guest in guests {
        party.world(guest).resource_mut::<Multiplayer>().leave();
    }
    party.run(5);
    party.join("Player", game());
    party.run(5);
    party.join("Player", game());
    party.arrive();
    party.run(5);
    for (player, health) in [(4, 22), (5, 33)] {
        let there = party.player(0, player);
        let has = party.world(0).get::<Health>(there);
        assert_eq!(has, Some(&Health(health)), "player {player}");
    }
}

/// More than fit in a packet, that never stand still.
fn restless(world: &mut World) -> Vec<Entity> {
    let one = |i: u32| {
        let at = Transform::from_xyz(i as f32, 0.0, 50.0);
        (Shared::default(), Health(1000 + i), at)
    };
    world.spawn_batch((0..100).map(one)).collect()
}

fn shake(mut all: Query<(&mut Transform, &Health), With<Shared>>, clock: Res<Clock>) {
    for (mut at, health) in &mut all {
        if health.0 >= 1000 && at.translation.is_finite() {
            at.translation.y = (clock.tick() % 7) as f32;
        }
    }
}

#[test]
fn our_own_player_is_put_right_in_a_crowd() {
    let mut host = game();
    host.add_systems(FixedTick, shake.run_if(decides));
    let mut party = Party::new(LinkConditions::default(), open(host, "town"));
    restless(party.world(0));
    let ann = party.join("ann", game());
    party.arrive();
    // Some of these come before the player, whatever the order.
    restless(party.world(0));
    party.run(30);
    // A little, and then to another place.
    for (by, jumps) in [(1.0, false), (90.0, true)] {
        let there = party.player(0, 2);
        let world = party.world(0);
        let mut at = world.get_mut::<Transform>(there).unwrap();
        at.translation.z += by;
        let end = at.translation;
        if jumps && let Some(mut motion) = world.get_mut::<quasar_components::Motion>(there) {
            motion.jump();
        }
        party.run(90);
        let here = party.place(ann, 2);
        assert!((here - end).length() < 0.01, "{here} is not {end}");
    }
}

/// What a player on foot does.
#[derive(Component, Clone, Default, Serialize, Deserialize)]
struct Stride {
    walk: Vec3,
    jump: bool,
}

/// How fast the ship goes and turns, and how fast it is to (a resource of the
/// host).
#[derive(Resource, Default)]
struct Course {
    speed: f32,
    turn: f32,
    wanted: [f32; 2],
}

fn stride(mut players: Query<(&Stride, &mut Character, &CharacterState), Without<Replica>>) {
    for (stride, mut character, state) in &mut players {
        character.walk = stride.walk;
        character.jump = f32::from(u8::from(stride.jump && state.on_ground)) * 5.0;
    }
}

fn sail(
    mut course: ResMut<Course>,
    clock: Res<Clock>,
    mut ships: Query<&mut Transform, With<Body>>,
) {
    let dt = clock.step_duration().as_secs_f32();
    let [speed, turn] = course.wanted;
    course.speed += (speed - course.speed).clamp(-10.0 * dt, 10.0 * dt);
    course.turn += (turn - course.turn).clamp(-0.5 * dt, 0.5 * dt);
    for mut ship in &mut ships {
        let ahead = ship.rotation * Vec3::X;
        ship.translation += ahead * course.speed * dt;
        ship.rotation = (Quat::from_rotation_y(course.turn * dt) * ship.rotation).normalize();
    }
}

/// A player stands, walks and jumps on a fast ship over a slow line, and stays
/// where it is on the deck that it sees.
#[test]
fn our_own_player_keeps_its_place_on_a_ship() {
    let make = || {
        let mut app = game();
        app.add_plugins(PhysicsPlugin::three_d())
            .add_player_input::<Stride>()
            .add_systems(FixedTick, stride);
        let slab = |size: Value| json!({"shape": {"kind": "box", "size": size}});
        let scene = Scene::builder("harbour")
            .node("quay", |n| {
                n.component("Transform", at(0.0, -0.5, 25.0))
                    .component("Collider", slab(json!([4000.0, 1.0, 20.0])))
            })
            .node("ship", |n| {
                n.component("Transform", at(0.0, -0.5, 0.0))
                    .component("Body", json!({"kind": "kinematic"}))
                    .component("Collider", slab(json!([60.0, 1.0, 30.0])))
                    .component("Shared", json!({}))
            })
            .node("player", |n| {
                n.component("Transform", at(3.0, 1.0, 5.0))
                    .component("Character", json!({}))
                    .component(
                        "Collider",
                        json!({"shape": {"kind": "capsule", "radius": 0.4, "height": 1.8}}),
                    )
                    .component("Stride", json!({"walk": [0.0, 0.0, 0.0], "jump": false}))
                    .component("EachPlayer", json!({}))
            })
            .build();
        app.world_mut()
            .resource_mut::<Scenes>()
            .define("harbour", scene);
        app
    };
    let line = LinkConditions {
        latency: 9,
        ..LinkConditions::default()
    };
    let mut host = open(make(), "harbour");
    host.init_resource::<Course>()
        .add_systems(FixedTick, sail.before(stride));
    let mut party = Party::new(line, host);
    let ann = party.join("ann", make());
    party.arrive();
    // Out of the way: the ship starts a little sooner or later for others.
    let own = party.player(0, 1);
    let mut own = party.world(0).get_mut::<Transform>(own).unwrap();
    own.translation = Vec3::new(-20.0, 1.0, -5.0);
    party.run(30);
    // Where Ann is on the ship, and in the world, as computer `i` has it.
    let place = |party: &mut Party, i: usize| {
        let at = party.place(i, 2);
        let world = party.world(i);
        let ship = node(world, "ship").unwrap();
        let ship = *world.get::<Transform>(ship).unwrap();
        (ship.rotation.inverse() * (at - ship.translation), at)
    };
    let stride = |party: &mut Party, walk: Vec3, jump: bool| {
        let player = party.player(ann, 2);
        let mut stride = party.world(ann).get_mut::<Stride>(player).unwrap();
        *stride = Stride { walk, jump };
    };

    // Standing still, while the ship gets going and turns.
    for (speed, turn) in [(20.0, 0.0), (20.0, 0.3)] {
        party.world(0).resource_mut::<Course>().wanted = [speed, turn];
        let (start, _) = place(&mut party, ann);
        for _ in 0..240 {
            party.run(1);
            let (now, _) = place(&mut party, ann);
            assert!((now - start).length() < 0.02, "{start} to {now}");
        }
        let (here, theirs) = (place(&mut party, ann).0, place(&mut party, 0).0);
        assert!((theirs - here).length() < 0.02, "{here} is not {theirs}");
    }
    // In the world it is never where the host has it.
    let (behind, ahead) = (place(&mut party, ann).1, place(&mut party, 0).1);
    assert!((behind - ahead).length() > 4.0, "the copy is far behind");

    // Jumping and walking: never pulled back, and where the host has it.
    party.world(0).resource_mut::<Course>().wanted = [20.0, 0.0];
    party.run(60);
    let mut before = place(&mut party, ann).0;
    for tick in 0..180 {
        let walk = if tick < 60 { Vec3::X * 3.0 } else { Vec3::ZERO };
        stride(&mut party, walk, tick % 50 == 20 && tick < 150);
        party.run(1);
        let (now, _) = place(&mut party, ann);
        let by = (now - before).with_y(0.0).length();
        assert!(by < 0.16, "{before} to {now}");
        before = now;
    }
    let (theirs, _) = place(&mut party, 0);
    assert!((theirs - before).length() < 0.1, "{theirs} is not {before}");

    // Off the side, onto the quay: step by step to where the host has it, as
    // the ship had gone on until the host heard of it.
    let mut before = place(&mut party, ann);
    let mut went = 0.0f32;
    for tick in 0..200 {
        let walk = if tick < 85 { Vec3::Z * 6.0 } else { Vec3::ZERO };
        stride(&mut party, walk, false);
        party.run(1);
        let now = place(&mut party, ann);
        let by = (now.1 - before.1).length().min((now.0 - before.0).length());
        went = went.max(by);
        before = now;
    }
    assert!(before.1.z > 16.0, "{} is not on the quay", before.1);
    assert!(went < 2.5, "it jumped by {went}");
    let (_, theirs) = place(&mut party, 0);
    assert!(
        (theirs - before.1).length() < 0.05,
        "{theirs} is not {}",
        before.1
    );
}

#[test]
fn what_is_nowhere_harms_nothing_else() {
    let mut host = game();
    host.add_systems(FixedTick, shake.run_if(decides));
    let mut party = Party::new(LinkConditions::default(), open(host, "town"));
    let all = restless(party.world(0));
    let ann = party.join("ann", game());
    let bob = party.join("bob", game());
    party.arrive();
    party.run(30);
    // Two bodies blew up, and Ann's game says that she walks nowhere.
    let mut at = party.world(0).get_mut::<Transform>(all[0]).unwrap();
    at.rotation.x = f32::NAN;
    let mut at = party.world(0).get_mut::<Transform>(all[1]).unwrap();
    at.translation.x = f32::NAN;
    party.press(ann, f32::NAN, 0.0);
    party.run(30);
    assert!(party.place(0, 2).x.is_nan());
    let places = |party: &mut Party| -> Vec<(u32, Vec3)> {
        let world = party.world(bob);
        let mut all = world.query_filtered::<(&Health, &Transform), With<Replica>>();
        let all = all.iter(world).filter(|(h, _)| h.0 >= 1000);
        all.map(|(h, at)| (h.0, at.translation)).collect()
    };
    let before = places(&mut party);
    party.run(3);
    let after = places(&mut party);
    // One that is at no distance is not near.
    assert_eq!(after.len(), 99);
    for ((id, was), (_, is)) in before.iter().zip(&after) {
        assert!(is.is_finite());
        assert_eq!(was != is, *id != 1000, "{id}: {was} to {is}");
    }
}

/// Changes what the host says, or counts it, and what a player did.
#[derive(Clone, Default)]
struct Tampers {
    with: Option<fn(&mut Value)>,
    inputs: Option<fn(&mut wire::Inputs)>,
    resources: Arc<AtomicUsize>,
    /// Lists of who plays.
    players: Arc<AtomicUsize>,
}

impl std::fmt::Debug for Tampers {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Tampers")
    }
}

impl wire::NetFormat for Tampers {
    fn write_from_host(&self, message: &wire::FromHost) -> Vec<u8> {
        if matches!(message, wire::FromHost::Resource { .. }) {
            self.resources.fetch_add(1, Ordering::Relaxed);
        }
        if matches!(message, wire::FromHost::Players(_)) {
            self.players.fetch_add(1, Ordering::Relaxed);
        }
        let mut value = serde_json::to_value(message).unwrap();
        let things = value.pointer_mut("/Things/things");
        if let (Some(with), Some(Value::Array(things))) = (self.with, things) {
            things.iter_mut().for_each(with);
        }
        serde_json::to_vec(&value).unwrap()
    }
    fn write_inputs(&self, inputs: &wire::Inputs) -> Vec<u8> {
        let mut inputs = inputs.clone();
        if let Some(change) = self.inputs {
            change(&mut inputs);
        }
        inputs.write(wire::PACKET)
    }
}

fn hosts_with(format: Tampers) -> Party {
    let host = game_with(MultiplayerPlugin {
        format: Arc::new(format),
        ..MultiplayerPlugin::default()
    });
    Party::new(LinkConditions::default(), open(host, "town"))
}

/// The list of who plays goes to everyone, so it is said only when it is
/// another, and once for all who came or left at a time.
#[test]
fn strangers_who_come_and_go_are_no_news() {
    let format = Tampers::default();
    let told = format.players.clone();
    let mut party = hosts_with(format);
    for name in ["ann", "bob", "cat", "dan"] {
        party.join(name, game());
    }
    party.arrive();
    party.run(10);
    // They came in the same tick.
    assert_eq!(told.swap(0, Ordering::Relaxed), 4);

    // They connect and leave without ever being ready.
    let config = EndpointConfig {
        protocol: 0x5153_0000 ^ (wire::VERSION << 20),
        ..EndpointConfig::default()
    };
    let mut now = 0;
    for _ in 0..3 {
        let stranger = |_| Client::new(party.network.endpoint(), 0, "x", config.clone());
        let mut strangers: Vec<_> = (0..3).map(stranger).collect();
        for _ in 0..60 {
            now += 16;
            strangers.iter_mut().for_each(|s| s.update(now).unwrap());
            party.run(1);
        }
        assert!(strangers.iter().all(|s| s.is_connected()));
        strangers.iter_mut().for_each(Client::disconnect);
        party.run(5);
    }
    assert_eq!(told.load(Ordering::Relaxed), 0);
    assert_eq!(party.world(1).resource::<Multiplayer>().players().len(), 5);

    // Two leave at once: the two others hear of it once.
    for i in [1, 2] {
        party.world(i).resource_mut::<Multiplayer>().leave();
    }
    party.run(10);
    assert_eq!(told.load(Ordering::Relaxed), 2);
    assert_eq!(party.world(3).resource::<Multiplayer>().players().len(), 3);
}

/// A host that lies is left, and nothing worse.
#[test]
fn a_host_that_says_nonsense_is_left() {
    let lies: [fn(&mut Value); 5] = [
        |thing| {
            if let Some(ids) = thing.pointer_mut("/Here/ids") {
                *ids = json!([]);
            }
        },
        // The door is its own handle.
        |thing| {
            if let Some(Value::Array(ids)) = thing.pointer_mut("/Here/ids")
                && ids.len() == 2
            {
                ids[1] = ids[0].clone();
            }
        },
        |thing| {
            if let Some(Value::Array(ids)) = thing.pointer_mut("/Here/ids") {
                ids.push(json!(77));
            }
        },
        // It hangs on itself.
        |thing| {
            if let Some(Value::Object(here)) = thing.get_mut("Here") {
                here["on"] = here["ids"][0].clone();
            }
        },
        |thing| *thing = json!({"Set": ["door", 5]}),
    ];
    for (i, lie) in lies.into_iter().enumerate() {
        let mut party = hosts_with(Tampers {
            with: Some(lie),
            ..Tampers::default()
        });
        let ann = party.join("ann", game());
        party.run(60);
        let m = party.world(ann).resource::<Multiplayer>();
        assert!(m.is_alone(), "lie {i}");
        assert_eq!(m.problem(), Some("misunderstood the host"), "lie {i}");
        assert_eq!(party.world(0).resource::<Multiplayer>().players().len(), 1);
    }
}

/// So does a player who lies: only their own player is theirs.
#[test]
fn a_player_who_sends_nonsense_moves_nobody_else() {
    let lies: [fn(&mut wire::Inputs); 5] = [
        // For everything there is.
        |inputs| {
            let all = |(_, kind, what): (_, u8, Vec<u8>)| {
                (0..40).map(move |id| (NetworkId(id), kind, what.clone()))
            };
            for tick in &mut inputs.ticks {
                *tick = std::mem::take(tick).into_iter().flat_map(all).collect();
            }
        },
        |inputs| inputs.first = u32::MAX - inputs.ticks.len() as u32,
        |inputs| inputs.ticks.iter_mut().flatten().for_each(|i| i.1 = 200),
        |inputs| {
            inputs
                .ticks
                .iter_mut()
                .flatten()
                .for_each(|i| i.2 = vec![9])
        },
        |inputs| inputs.seen = -1e300,
    ];
    for (i, lie) in lies.into_iter().enumerate() {
        let mut party = Party::new(LinkConditions::default(), open(game(), "town"));
        let liar = game_with(MultiplayerPlugin {
            format: Arc::new(Tampers {
                inputs: Some(lie),
                ..Tampers::default()
            }),
            ..MultiplayerPlugin::default()
        });
        let ann = party.join("ann", liar);
        let bob = party.join("bob", game());
        party.arrive();
        let at = [1, 3].map(|p| party.place(0, p));
        party.press(ann, 1.0, 0.0);
        party.run(30);
        assert_eq!([1, 3].map(|p| party.place(0, p)), at, "lie {i}");
        party.press(bob, 0.0, 1.0);
        party.run(30);
        assert!(party.place(0, 3).z > 2.0, "lie {i}");
    }
}

#[test]
fn what_is_shared_can_change_places_in_one_tick() {
    let mut party = Party::new(LinkConditions::default(), open(game(), "town"));
    let one = |health| (Health(health), Transform::default());
    let world = party.world(0);
    let first = world.spawn((one(100), Shared::default())).id();
    let second = world.spawn(one(101)).id();
    let part = world.spawn((one(102), ChildOf(first))).id();
    let ann = party.join("ann", game());
    party.arrive();
    party.run(5);
    // Health, and that of what it hangs on.
    let seen = |party: &mut Party| -> Vec<(u32, u32)> {
        let world = party.world(ann);
        let mut all = world.query::<(&Health, Option<&ChildOf>)>();
        let health = |e: Entity| world.get::<Health>(e).map_or(0, |h| h.0);
        let all = all
            .iter(world)
            .map(|(h, on)| (h.0, on.map_or(0, |on| health(on.parent()))));
        let mut all: Vec<_> = all.filter(|(h, _)| *h >= 100).collect();
        all.sort_unstable();
        all
    };
    assert_eq!(seen(&mut party), [(100, 0), (102, 100)]);
    let world = party.world(0);
    world.entity_mut(first).remove::<Shared>();
    world.entity_mut(second).insert(Shared::default());
    party.run(5);
    assert_eq!(seen(&mut party), [(101, 0)]);
    party.world(0).entity_mut(part).insert(ChildOf(second));
    party.run(5);
    assert_eq!(seen(&mut party), [(101, 0), (102, 101)]);
    let world = party.world(0);
    world.entity_mut(part).despawn();
    world.spawn((one(103), ChildOf(second)));
    party.run(5);
    assert_eq!(seen(&mut party), [(101, 0), (103, 101)]);
    party.world(0).entity_mut(second).despawn();
    party.run(5);
    assert_eq!(seen(&mut party), []);
}

#[test]
fn a_shared_resource_is_sent_once_while_the_world_loads() {
    let format = Tampers::default();
    let count = format.resources.clone();
    let mut party = hosts_with(format);
    let one = |i| (Shared::default(), Health(i), Transform::default());
    party.world(0).spawn_batch((0..2000).map(one));
    let ann = party.join("ann", game());
    let mut ticks = 0;
    let is_joining = |party: &mut Party| {
        let m = party.world(ann).resource::<Multiplayer>();
        m.is_joining()
    };
    while is_joining(&mut party) {
        party.run(1);
        ticks += 1;
        assert!(ticks < 600);
    }
    assert!(ticks > 10, "it takes a while: {ticks}");
    assert_eq!(count.load(Ordering::Relaxed), 1);
    // Looked at, but the same; and then another one.
    party.world(0).resource_mut::<Score>().0 = 0;
    party.run(5);
    party.world(0).resource_mut::<Score>().0 = 8;
    party.run(5);
    assert_eq!(count.load(Ordering::Relaxed), 2);
    assert_eq!(party.world(ann).resource::<Score>().0, 8);
}

#[test]
#[should_panic(expected = "bytes in a packet")]
fn an_input_that_is_too_large_is_found_while_testing() {
    use wire::NetFormat;
    let inputs = wire::Inputs {
        ticks: vec![vec![(NetworkId(1), 0, vec![0; 2000])]],
        ..wire::Inputs::default()
    };
    wire::Checked(wire::UsualMessages).write_inputs(&inputs);
}

#[test]
fn only_what_is_near_or_for_everyone() {
    let mut party = Party::new(BAD, open(game(), "town"));
    party.world(0).resource_mut::<Multiplayer>().settings.reach = Some(50.0);
    let near = |x: f32, health: u32, shared: Shared| {
        (Transform::from_xyz(x, 0.0, 0.0), Health(health), shared)
    };
    let world = party.world(0);
    let goes = world.spawn(near(40.0, 100, Shared::default())).id();
    world.spawn(near(80.0, 101, Shared::default()));
    let everywhere = Shared {
        everywhere: true,
        ..Shared::default()
    };
    world.spawn(near(9000.0, 102, everywhere));
    let wide = Shared {
        reach: 100.0,
        ..Shared::default()
    };
    world.spawn(near(80.0, 103, wide));
    let cellar = world.spawn(Level::new("cellar")).id();
    world.spawn((near(0.0, 104, Shared::default()), ChildOf(cellar)));
    let ann = party.join("ann", game());
    party.arrive();
    party.run(30);
    let seen = |party: &mut Party| -> Vec<u32> {
        let world = party.world(ann);
        let mut all = world.query::<&Health>();
        let mut all: Vec<u32> = all.iter(world).map(|h| h.0).filter(|h| *h >= 100).collect();
        all.sort_unstable();
        all
    };
    assert_eq!(seen(&mut party), [100, 102, 103]);
    // A little beyond it stays, further off it goes.
    let put = |party: &mut Party, x: f32| {
        let mut at = party.world(0).get_mut::<Transform>(goes).unwrap();
        at.translation.x = x;
        party.run(50);
    };
    put(&mut party, 54.0);
    assert_eq!(seen(&mut party), [100, 102, 103]);
    put(&mut party, 70.0);
    assert_eq!(seen(&mut party), [102, 103]);
    put(&mut party, 10.0);
    assert_eq!(seen(&mut party), [100, 102, 103]);
}

/// Ships in groups of their own, each with its own origin, are all in the
/// place that their groups are named after.
#[test]
fn groups_of_a_place_look_like_one_to_players() {
    use quasar_components::level::move_to_level;
    use quasar_components::position::set_origin;
    use quasar_components::{Motion, Origins};
    use quasar_math::DVec3;
    let conditions = LinkConditions {
        latency: 2,
        ..LinkConditions::default()
    };
    let mut party = Party::new(conditions, open(game(), "town"));
    let world = party.world(0);
    let mut level = |name: &str, order, x: f64| {
        let level = world.spawn(Level::new(name).with_order(order)).id();
        set_origin(world, InLevel::new(level), DVec3::new(x, 0.0, 0.0));
        InLevel::new(level)
    };
    let west = level("", 1, 1000.0);
    let east = level("", 2, 3000.0);
    let elsewhere = level("elsewhere", 0, 0.0);
    let ship = |world: &mut World, level: InLevel, x: f32, name: u32| {
        let on = ChildOf(level.entity().unwrap());
        let ship = (Transform::from_xyz(x, 0.0, 0.0), Health(name));
        world.spawn((ship, Shared::default(), on)).id()
    };
    let first = ship(world, west, 100.0, 101);
    ship(world, east, 5.0, 102);
    ship(world, elsewhere, 0.0, 103);
    let ann = party.join("ann", game());
    party.arrive();
    party.run(20);
    let seen = |party: &mut Party| -> Vec<(u32, f64, u8)> {
        let world = party.world(ann);
        let mut all = world.query::<(&Health, &Transform, &InLevel, &Motion)>();
        let origins = world.resource::<Origins>();
        let mut all: Vec<_> = all
            .iter(world)
            .filter(|(h, ..)| h.0 > 100)
            .map(|(h, at, level, motion)| {
                assert_eq!(*level, InLevel::MAIN);
                let x = origins.to_world(*level, at.translation).x;
                (h.0, x, motion.jumps())
            })
            .collect();
        all.sort_unstable_by_key(|a| a.0);
        all
    };
    let before = seen(&mut party);
    let places: Vec<_> = before.iter().map(|s| (s.0, s.1)).collect();
    assert_eq!(places, [(101, 1100.0), (102, 3005.0)]);

    // It sails on, and changes groups on the way: ann sees it go smoothly.
    let mut last = before[0].1;
    for tick in 0..60 {
        let world = party.world(0);
        let mut at = *world.get::<Transform>(first).unwrap();
        at.translation.x += 2.0;
        world.entity_mut(first).insert(at);
        if tick == 25 {
            at.translation.x -= 2000.0;
            move_to_level(world, first, east, at);
        }
        party.run(1);
        let now = seen(&mut party);
        assert_eq!(now.len(), 2, "tick {tick}");
        assert_eq!(now[0].2, before[0].2, "a jump in tick {tick}");
        let step = now[0].1 - last;
        assert!((0.0..=4.0).contains(&step), "{step} in tick {tick}");
        last = now[0].1;
    }
    assert!(last > 1180.0);
    // To another spot it still jumps, and out of the place it is gone.
    move_to_level(party.world(0), first, west, Transform::IDENTITY);
    party.run(20);
    let now = seen(&mut party);
    assert_eq!((now[0].1, now[0].2 != before[0].2), (1000.0, true));
    move_to_level(party.world(0), first, elsewhere, Transform::IDENTITY);
    party.run(20);
    assert_eq!(seen(&mut party).len(), 1);
}

#[test]
fn bodies_are_moved_by_the_host_only() {
    let make = || {
        let mut app = game();
        app.add_plugins(PhysicsPlugin::three_d());
        let scene = Scene::builder("yard")
            .node("floor", |n| {
                n.component("Transform", at(0.0, -0.5, 0.0)).component(
                    "Collider",
                    json!({"shape": {"kind": "box", "size": [40.0, 1.0, 40.0]}}),
                )
            })
            .node("ball", |n| {
                n.component("Transform", at(0.0, 6.0, 0.0))
                    .component("Body", json!({}))
                    .component("Velocity", json!({"linear": [2.0, 0.0, 0.0]}))
                    .component(
                        "Collider",
                        json!({"shape": {"kind": "sphere", "radius": 0.5}}),
                    )
                    .component("Shared", json!({}))
            })
            .node("player", |n| {
                n.component("Transform", at(0.0, 0.0, 9.0))
                    .component("EachPlayer", json!({}))
            })
            .build();
        app.world_mut()
            .resource_mut::<Scenes>()
            .define("yard", scene);
        app
    };
    let mut party = Party::new(BAD, open(make(), "yard"));
    let ann = party.join("ann", make());
    party.arrive();
    let mut before = None;
    for _ in 0..200 {
        party.run(1);
        let world = party.world(ann);
        let ball = node(world, "ball").unwrap();
        let now = world.get::<Transform>(ball).unwrap().translation;
        if let Some(before) = before {
            assert!((now - before as Vec3).length() < 0.5, "{before} to {now}");
        }
        before = Some(now);
    }
    let ball = node(party.world(0), "ball").unwrap();
    let world = party.world(0);
    let there = world.get::<Transform>(ball).unwrap().translation;
    let speed = world.get::<Velocity>(ball).unwrap().linear.length();
    let off = (before.unwrap() - there).length();
    assert!(
        there.x > 1.0 && off < 0.05 + speed * 0.5,
        "{there}, {off} away"
    );
}

/// Moves the ship and what docked by 0.5 a tick, and turns the turret.
fn cruise(mut all: Query<(&SceneId, &mut Transform)>) {
    for (id, mut at) in &mut all {
        match &*id.0 {
            "ship" | "docked" => at.translation.x += 0.5,
            "turret" => at.translation.y += 0.01,
            _ => {}
        }
    }
}

#[test]
fn what_we_steer_is_shown_sooner_with_all_that_hangs_on_it() {
    let scene = || {
        Scene::builder("sea")
            .node("ship", |n| {
                n.component("Transform", at(0.0, 0.0, 0.0))
                    .component("Shared", json!({}))
            })
            .node("turret", |n| {
                n.parent("ship").component("Transform", at(0.0, 0.0, 0.0))
            })
            .node("docked", |n| {
                n.component("Transform", at(0.0, 0.0, 9.0))
                    .component("Shared", json!({}))
            })
            .node("player", |n| {
                n.component("Transform", at(0.0, 0.0, 0.0))
                    .component("EachPlayer", json!({}))
            })
            .build()
    };
    let make = || {
        let mut app = game();
        let mut scenes = app.world_mut().resource_mut::<Scenes>();
        scenes.define("sea", scene());
        app
    };
    for (line, gain) in [(LinkConditions::default(), 1.4), (BAD, 1.0)] {
        let mut host = open(make(), "sea");
        host.add_systems(FixedTick, cruise);
        let mut party = Party::new(line, host);
        let ann = party.join("ann", make());
        party.arrive();
        party.run(200);
        // How many ticks the ship is behind the host's.
        let look = |party: &mut Party| {
            let place = |world: &mut World, id: &str| {
                let node = node(world, id).unwrap();
                world.get::<Transform>(node).unwrap().translation
            };
            let there = place(party.world(0), "ship").x;
            let world = party.world(ann);
            let ship = place(world, "ship").x;
            let parts = [place(world, "docked").x, place(world, "turret").y * 50.0];
            ((there - ship) / 0.5, ship, parts)
        };
        let mut lags = Vec::new();
        let (_, mut before, [_, turret]) = look(&mut party);
        let apart = before - turret;
        for i in 0..300 {
            if i == 100 || i == 200 {
                for id in ["ship", "docked"] {
                    let world = party.world(ann);
                    let e = node(world, id).unwrap();
                    if i == 100 {
                        world.entity_mut(e).insert(LeastDelay);
                    } else {
                        world.entity_mut(e).remove::<LeastDelay>();
                    }
                }
            }
            party.run(1);
            let (lag, ship, [docked, turret]) = look(&mut party);
            assert_eq!(ship, docked, "they stay together");
            assert!(i < 100 || ship > before, "{i}: it stops");
            assert!(ship - before < 0.5 * 1.5, "{i}: {before} to {ship}");
            assert!((ship - turret - apart).abs() < 0.1, "{i}: {ship} {turret}");
            before = ship;
            lags.push(lag);
        }
        let mean = |r: std::ops::Range<usize>| lags[r.clone()].iter().sum::<f32>() / r.len() as f32;
        let (usual, soon, after) = (mean(50..100), mean(150..200), mean(250..300));
        assert!(
            usual - soon > gain && after - soon > gain,
            "{usual} {soon} {after}"
        );
    }
}

#[test]
fn everyone_digs_in_the_same_ground() {
    let folder = tempfile::tempdir().unwrap();
    std::fs::write(
        folder.path().join("blocks.toml"),
        "[[block]]\nname = \"stone\"\ncolor = \"#888888\"\n[[block]]\nname = \"wood\"\ncolor = \"#886644\"",
    )
    .unwrap();
    let make = |folder: &Path| {
        let mut app = game();
        app.insert_resource(quasar_components::AssetRoot::folder(folder))
            .add_plugins((VoxelPlugin, TileMapPlugin));
        let world: VoxelWorld = serde_json::from_value(json!({
            "blocks": "blocks.toml", "distance": 3, "bottom": 0, "height": 64
        }))
        .unwrap();
        let world = serde_json::to_value(world).unwrap();
        let scene = Scene::builder("mine")
            .node("ground", |n| {
                n.component("Transform", at(0.0, 0.0, 0.0))
                    .component("VoxelWorld", world)
                    .component("Shared", json!({}))
            })
            .node("player", |n| {
                n.component("Transform", at(0.0, 20.0, 0.0))
                    .component("EachPlayer", json!({}))
                    .component("VoxelViewer", json!({}))
            })
            .build();
        app.world_mut()
            .resource_mut::<Scenes>()
            .define("mine", scene);
        app
    };
    let _ = VoxelViewer::default();
    let ground = |world: &mut World| node(world, "ground").unwrap();
    let mut party = Party::new(BAD, open(make(folder.path()), "mine"));
    party.run(5);
    let set = |party: &mut Party, cell: IVec3, name: &str| {
        let world = party.world(0);
        let ground = ground(world);
        world
            .get_mut::<Voxels>(ground)
            .unwrap()
            .set(cell, name)
            .unwrap();
    };
    for x in 0..60 {
        set(&mut party, IVec3::new(x, 3, 0), "stone");
    }
    let ann = party.join("ann", make(folder.path()));
    party.arrive();
    let name = |party: &mut Party, i: usize, cell: IVec3| {
        let world = party.world(i);
        let ground = ground(world);
        world.get::<Voxels>(ground).unwrap().name(cell).to_owned()
    };
    assert_eq!(name(&mut party, ann, IVec3::new(5, 3, 0)), "stone");
    party.run(60);
    assert_eq!(name(&mut party, ann, IVec3::new(59, 3, 0)), "stone");
    // One more, one less, one other, and one that is as before.
    set(&mut party, IVec3::new(5, 4, 0), "wood");
    set(&mut party, IVec3::new(6, 3, 0), "air");
    set(&mut party, IVec3::new(7, 3, 0), "wood");
    set(&mut party, IVec3::new(40, 30, 0), "wood");
    party.run(60);
    for i in [0, ann] {
        for (x, y, is) in [
            (5, 4, "wood"),
            (6, 3, "air"),
            (7, 3, "wood"),
            (8, 3, "stone"),
        ] {
            assert_eq!(
                name(&mut party, i, IVec3::new(x, y, 0)),
                is,
                "{x} {y} at {i}"
            );
        }
        assert_eq!(name(&mut party, i, IVec3::new(40, 30, 0)), "wood");
    }
    let _ = (InLevel::MAIN, std::any::type_name::<(TileMap, TileGrid)>());
}

/// A ship flies past with all its blocks, is built on and breaks in two.
#[test]
fn everyone_sees_the_same_ship() {
    let folder = tempfile::tempdir().unwrap();
    std::fs::write(
        folder.path().join("blocks.toml"),
        "[[block]]\nname = \"stone\"\ncolor = \"#888888\"\n[[block]]\nname = \"wood\"\ncolor = \"#886644\"",
    )
    .unwrap();
    let make = || {
        let mut app = game();
        app.insert_resource(quasar_components::AssetRoot::folder(folder.path()))
            .add_plugins((VoxelPlugin, PhysicsPlugin::three_d()));
        let mut physics = app.world_mut().resource_mut::<PhysicsSettings>();
        physics.gravity = Vec3::ZERO;
        let scene = Scene::builder("space")
            .node("player", |n| {
                n.component("Transform", at(0.0, 0.0, 0.0))
                    .component("EachPlayer", json!({}))
            })
            .build();
        app.world_mut()
            .resource_mut::<Scenes>()
            .define("space", scene);
        app
    };
    let mut party = Party::new(BAD, open(make(), "space"));
    let ship = (
        VoxelWorld::grid("blocks.toml"),
        Transform::from_xyz(-90.0, 5.0, 0.0),
        Body::default(),
        Velocity {
            linear: Vec3::new(4.0, 0.0, 0.0),
            angular: Vec3::ZERO,
        },
        Shared::default(),
    );
    let world = party.world(0);
    let ship = world.spawn(ship).id();
    quasar_systems::voxel::load_now(world);
    let mut blocks = world.get_mut::<Voxels>(ship).unwrap();
    blocks
        .fill(IVec3::ZERO, IVec3::new(59, 1, 3), "stone")
        .unwrap();
    let ann = party.join("ann", make());
    party.arrive();
    party.run(60);
    let grids = |party: &mut Party, i: usize| -> Vec<(Entity, Vec3)> {
        let world = party.world(i);
        let mut all = world.query::<(Entity, &Voxels, &Transform)>();
        all.iter(world)
            .map(|(e, _, at)| (e, at.translation))
            .collect()
    };
    let theirs = grids(&mut party, ann);
    assert_eq!(theirs.len(), 1);
    let copy = theirs[0].0;
    // Smoothly, wherever it is.
    let mut before = theirs[0].1;
    let mut far = 0.0f32;
    for tick in 0..100 {
        party.run(1);
        if tick == 50 {
            let world = party.world(0);
            let mut blocks = world.get_mut::<Voxels>(ship).unwrap();
            blocks.set(IVec3::new(10, 2, 0), "wood").unwrap();
        }
        let now = party.world(ann).get::<Transform>(copy).unwrap().translation;
        assert!((now - before).length() < 0.4, "{before} to {now}");
        far = far.max(now.x - before.x);
        before = now;
    }
    assert!(far > 0.0);
    let name = |party: &mut Party, i: usize, e: Entity, cell: [i32; 3]| {
        let voxels = party.world(i).get::<Voxels>(e).unwrap();
        voxels.name(cell.into()).to_owned()
    };
    assert_eq!(name(&mut party, ann, copy, [10, 2, 0]), "wood");
    assert_eq!(name(&mut party, ann, copy, [59, 1, 3]), "stone");

    // Cut in two.
    let mut blocks = party.world(0).get_mut::<Voxels>(ship).unwrap();
    blocks
        .fill(IVec3::new(40, 0, 0), IVec3::new(40, 1, 3), "air")
        .unwrap();
    party.run(60);
    assert_eq!(grids(&mut party, 0).len(), 2);
    let theirs = grids(&mut party, ann);
    assert_eq!(theirs.len(), 2);
    let piece = theirs.iter().find(|(e, _)| *e != copy).unwrap().0;
    assert_eq!(name(&mut party, ann, copy, [59, 1, 3]), "air");
    assert_eq!(name(&mut party, ann, copy, [39, 1, 3]), "stone");
    assert_eq!(name(&mut party, ann, piece, [59, 1, 3]), "stone");
    assert_eq!(name(&mut party, ann, piece, [39, 1, 3]), "air");
}

/// Holes, hills and felled trees, those of before and those of now; and the
/// hour.
#[cfg(all(feature = "terrain", feature = "sky"))]
#[test]
fn everyone_is_on_the_same_land() {
    use quasar_components::DayTime;
    use quasar_systems::foliage::TerrainPlants;
    use quasar_systems::physics::PhysicsPlugin;
    use quasar_systems::sky::SkyPlugin;
    use quasar_systems::terrain::{Brush, Stroke, TerrainLand};
    let make = || {
        let mut app = game();
        app.add_plugins((PhysicsPlugin::three_d(), SkyPlugin));
        let scene = Scene::builder("planet")
            .node("land", |n| {
                n.component("Transform", at(0.0, 0.0, 0.0))
                    .component("Terrain", json!({"size": [0, 0]}))
                    .component("Foliage", json!({}))
                    .component("Shared", json!({}))
            })
            .node("air", |n| {
                n.component("DayTime", json!({"hour": 6.0, "day_length": 240.0}))
                    .component("Shared", json!({}))
            })
            .node("player", |n| {
                n.component("Transform", at(0.0, 20.0, 0.0))
                    .component("EachPlayer", json!({}))
            });
        let mut scenes = app.world_mut().resource_mut::<Scenes>();
        scenes.define("planet", scene.build());
        app
    };
    fn dig(party: &mut Party, x: f32, by: f32) {
        let world = party.world(0);
        let mut land = world.query::<&mut TerrainLand>();
        let brush = Brush {
            at: [x, 0.0],
            radius: 6.0,
            ..Brush::default()
        };
        let mut land = land.single_mut(world).unwrap();
        land.apply(&brush, &Stroke::Raise(by)).unwrap();
    }
    fn height(party: &mut Party, i: usize, x: f32) -> f32 {
        let world = party.world(i);
        let mut land = world.query::<&TerrainLand>();
        land.single(world).unwrap().height(x, 0.0).unwrap()
    }
    fn plants(party: &mut Party, i: usize) -> Mut<'_, TerrainPlants> {
        let world = party.world(i);
        let mut plants = world.query::<&mut TerrainPlants>();
        plants.single_mut(world).unwrap()
    }
    let mut party = Party::new(BAD, open(make(), "planet"));
    party.run(5);
    dig(&mut party, 0.0, -3.0);
    dig(&mut party, 5000.0, -4.0);
    let tree = plants(&mut party, 0).kinds().find("tree").unwrap();
    let first = plants(&mut party, 0)
        .add(tree, [8.0, 8.0], 0.0, 1.0)
        .unwrap();
    let ann = party.join("ann", make());
    party.arrive();
    assert_eq!(height(&mut party, ann, 0.0), -3.0);
    party.run(60);
    assert_eq!(height(&mut party, ann, 5000.0), -4.0);
    let has = |party: &mut Party, i: usize, id| {
        let world = party.world(i);
        let mut both = world.query::<(&TerrainLand, &TerrainPlants)>();
        let (land, plants) = both.single(world).unwrap();
        plants.get(land, id).is_some()
    };
    assert!(has(&mut party, ann, first));
    // Deeper, elsewhere, and level again.
    dig(&mut party, 0.0, -2.0);
    dig(&mut party, 900.0, 7.0);
    dig(&mut party, 5000.0, 4.0);
    assert!(plants(&mut party, 0).remove(first));
    let second = plants(&mut party, 0).add(tree, [-900.0, 8.0], 0.0, 1.0);
    let world = party.world(0);
    let mut air = world.query::<&mut DayTime>();
    let mut day = air.single_mut(world).unwrap();
    day.hour = 15.0;
    party.run(60);
    for i in [0, ann] {
        for (x, is) in [(0.0, -5.0), (900.0, 7.0), (5000.0, 0.0)] {
            assert_eq!(height(&mut party, i, x), is, "{x} at {i}");
        }
        assert!(!has(&mut party, i, first) && has(&mut party, i, second.unwrap()));
        let world = party.world(i);
        let mut air = world.query::<&DayTime>();
        let day = air.single(world).unwrap();
        assert!((day.hour - 15.0).abs() < 0.5, "{} at {i}", day.hour);
    }
}

#[test]
fn a_saved_game_has_everyone_in_it() {
    let folder = tempfile::tempdir().unwrap();
    let make = || {
        let mut app = game();
        app.add_plugins(SavesPlugin::new(folder.path()));
        app
    };
    let mut party = Party::new(LinkConditions::default(), open(make(), "town"));
    party.world(0).resource_mut::<Saves>().start("one", "One");
    let ann = party.join("ann", game());
    party.arrive();
    let bob = party.join("bob", game());
    party.arrive();
    party.run(10);
    let give = |party: &mut Party, player: u32, health: u32| {
        let entity = party.player(0, player);
        let world = party.world(0);
        world.get_mut::<Health>(entity).unwrap().0 = health;
        world.entity_mut(entity).insert(Persistent);
    };
    give(&mut party, 1, 1);
    give(&mut party, 2, 2);
    give(&mut party, 3, 3);
    party.world(bob).resource_mut::<Multiplayer>().leave();
    party.run(10);
    quasar_systems::saves::save_now(party.world(0)).unwrap();
    // It changes for the worse, and the host goes back.
    let two = party.player(0, 2);
    party.world(0).get_mut::<Health>(two).unwrap().0 = 0;
    party.world(0).resource_mut::<Saves>().load("one");
    party.run(60);
    let health = |party: &mut Party, i: usize, player: u32| {
        let entity = party.player(i, player);
        party.world(i).get::<Health>(entity).unwrap().0
    };
    for i in [0, ann] {
        assert_eq!([1, 2].map(|p| health(&mut party, i, p)), [1, 2], "at {i}");
    }
    drop(party);

    // Another day: bob is first.
    let mut host = open(make(), "menu");
    host.world_mut().resource_mut::<Saves>().load("one");
    step(&mut host, 5);
    let mut party = Party::new(LinkConditions::default(), host);
    let bob = party.join("bob", game());
    party.arrive();
    party.run(10);
    assert_eq!(health(&mut party, bob, 2), 3);
    assert_eq!(health(&mut party, bob, 1), 1);
}

/// What a crowd costs. Prints it with `--release -- --ignored --nocapture`.
#[test]
#[ignore = "measures"]
fn a_crowd() {
    #[derive(Component)]
    struct Restless(f32);
    let mut host = game();
    host.world_mut().resource_mut::<Scenes>().open("town");
    step(&mut host, 3);
    for i in 0..4000 {
        let place = Vec3::new((i % 64) as f32, 0.0, (i / 64) as f32);
        let mut one = host.world_mut().spawn((
            Shared::default(),
            Health(i),
            Transform::from_translation(place),
        ));
        if i % 4 == 0 {
            one.insert(Restless(i as f32));
        }
    }
    host.add_systems(FixedTick, |mut all: Query<(&mut Transform, &Restless)>| {
        for (mut at, restless) in &mut all {
            at.translation.x += (at.translation.z + restless.0).sin() * 0.05;
        }
    });
    let time = |app: &mut App, ticks: u32| {
        let start = std::time::Instant::now();
        step(app, ticks);
        start.elapsed().as_secs_f64() * 1e3 / f64::from(ticks)
    };
    let alone = time(&mut host, 100);
    let mut party = Party::new(LinkConditions::default(), host);
    for i in 0..4 {
        party.join(&format!("guest {i}"), game());
    }
    party.arrive();
    party.run(60);
    let (mut hosting, mut joined) = (0.0, 0.0);
    for _ in 0..300 {
        party.network.step();
        hosting += time(&mut party.apps[0], 1) / 300.0;
        for app in &mut party.apps[1..] {
            joined += time(app, 1) / 1200.0;
        }
    }
    let (sent, _) = party.world(0).resource::<Multiplayer>().traffic();
    println!(
        "4000 shared, 1000 moving, 4 guests: tick alone {alone:.2} ms, hosting {hosting:.2} ms, joined {joined:.2} ms, {} kB/s to each",
        sent / 4000
    );
}

/// By name, through a store that is only pretended.
#[test]
fn friends_find_each_other_without_an_address() {
    use quasar_systems::multiplayer::friends::*;
    fn invited(mut asked: MessageReader<WantsToJoin>, mut friends: ResMut<Friends>) {
        for wish in asked.read() {
            friends.join(wish.game);
        }
    }
    let network = MemoryNetwork::new(BAD, 3);
    let store = PretendStore::on(network.clone());
    let signed_in = |name: &str, scene: &str| {
        let mut app = game();
        app.add_plugins(FriendsPlugin::new(store.player(name)))
            .add_systems(FixedTick, invited);
        open(app, scene)
    };
    let mut party = Party {
        network,
        apps: vec![
            signed_in("ada", "town"),
            signed_in("ben", "menu"),
            signed_in("cy", "menu"),
        ],
    };
    let host = |world: &mut World| {
        world.resource_scope(|world, mut friends: Mut<Friends>| {
            friends.host(&mut world.resource_mut::<Multiplayer>());
        });
    };
    host(party.world(0));
    party.run(2);
    assert!(party.world(0).resource::<Friends>().game().is_some());
    // Ben is invited, Cy sees that Ada plays.
    party.world(0).resource_mut::<Friends>().invite(Some(1));
    party.run(3);
    assert!(party.world(1).resource::<Multiplayer>().is_joined());
    let ada = party.world(2).resource::<Friends>().list().remove(0);
    assert_eq!((ada.name.as_str(), ada.online), ("ada", true));
    party
        .world(2)
        .resource_mut::<Friends>()
        .join(ada.game.unwrap());
    assert!(party.world(2).resource::<Friends>().is_looking());
    party.run(2);
    party.arrive();
    party.run(30);
    for i in 0..3 {
        let players = party.world(i).resource::<Multiplayer>().players().clone();
        let names: Vec<_> = players.values().map(String::as_str).collect();
        assert_eq!(names.len(), 3, "{names:?}");
        assert!(
            ["ada", "ben", "cy"].iter().all(|n| names.contains(n)),
            "{names:?}"
        );
    }
    // The game ends, and is not on the list any more.
    party.world(0).resource_mut::<Multiplayer>().leave();
    party.run(5);
    let friends = party.world(2).resource_mut::<Friends>();
    assert!(friends.list().iter().all(|f| f.game.is_none()));
    party
        .world(2)
        .resource_mut::<Friends>()
        .join(ada.game.unwrap());
    party.run(2);
    let friends = party.world(2).resource::<Friends>();
    assert_eq!(friends.problem(), Some("That game is over."));
    assert!(!friends.is_looking());
}

/// A consumer with code-owned entities and no Scenes plugin, as in the module example.
fn code_owned_game() -> App {
    let mut app = App::new();
    app.add_plugins((ComponentsPlugin, MultiplayerPlugin::default()));
    app.register_component::<Health>();
    app
}

fn replica_healths(world: &mut World) -> Vec<(u32, u32)> {
    let mut q = world.query_filtered::<(&NetworkId, &Health), With<Replica>>();
    let mut ids: Vec<_> = q.iter(world).map(|(id, health)| (id.0, health.0)).collect();
    ids.sort_unstable();
    ids
}

fn code_host(health: &[u32]) -> App {
    let mut host = code_owned_game();
    for &value in health {
        host.world_mut()
            .spawn((Shared::default(), Health(value), Transform::default()));
    }
    host
}

#[derive(Resource, Default)]
struct EndedGames(Vec<String>);

fn note_endings(mut ended: MessageReader<MultiplayerEnded>, mut log: ResMut<EndedGames>) {
    log.0.extend(ended.read().map(|event| event.why.clone()));
}

/// A client with a player of its own in a first game that is over, and the
/// entities the host had put there.
fn after_a_game() -> (App, Vec<Entity>) {
    let mut host = code_host(&[101, 102]);
    // The guest's own player, with something in its hand.
    let thing = (Shared::default(), Health(103), Transform::default());
    let player = host.world_mut().spawn(thing).id();
    host.world_mut()
        .spawn((Health(104), Transform::default(), ChildOf(player)));
    let mut first = Party::new(LinkConditions::default(), host);
    let guest = first.join("ann", code_owned_game());
    first.arrive();
    let me = first.world(guest).resource::<Multiplayer>().me();
    first.world(0).entity_mut(player).insert(Owner(me));
    first.run(10);
    let world = first.world(guest);
    world.spawn(Health(999));
    let mut mine = world.query_filtered::<&Health, With<Mine>>();
    assert_eq!(mine.single(world).unwrap().0, 103);
    first.world(0).resource_mut::<Multiplayer>().leave();
    first.run(30);
    let world = first.world(guest);
    assert!(world.resource::<Multiplayer>().is_alone());
    let mut numbered = world.query_filtered::<Entity, With<NetworkId>>();
    let old: Vec<Entity> = numbered.iter(world).collect();
    assert!(old.len() >= 3, "it all stays to be looked at");
    (first.apps.pop().unwrap(), old)
}

fn all_healths(world: &mut World) -> Vec<u32> {
    let mut all: Vec<u32> = world.query::<&Health>().iter(world).map(|h| h.0).collect();
    all.sort_unstable();
    all
}

#[test]
fn another_game_takes_the_place_of_the_last_one() {
    let (mut client, old) = after_a_game();
    // One is the game's own from now on.
    let world = client.world_mut();
    let is_102 = |e: &&Entity| world.get::<Health>(**e) == Some(&Health(102));
    let kept = *old.iter().find(is_102).unwrap();
    world.entity_mut(kept).remove::<(NetworkId, Replica)>();

    let mut second = Party::new(LinkConditions::default(), code_host(&[201]));
    let guest = second.join("ann", client);
    assert!(all_healths(second.world(guest)).contains(&101), "not yet");
    second.arrive();
    second.run(30);
    let world = second.world(guest);
    assert_eq!(all_healths(world), [102, 201, 999]);
    assert!(world.resource::<NetworkIds>().duplicates().is_empty());
    assert_eq!(world.query::<&Mine>().iter(world).count(), 0);

    // Straight from one game to the next, without a tick in between.
    let client = second.apps.pop().unwrap();
    let mut third = Party::new(LinkConditions::default(), code_host(&[301, 302]));
    let guest = third.join("ann", client);
    third.arrive();
    third.run(30);
    assert_eq!(all_healths(third.world(guest)), [102, 301, 302, 999]);
}

#[test]
fn the_last_game_can_be_cleared_at_any_time() {
    let (mut client, old) = after_a_game();
    for _ in 0..2 {
        (client.world_mut().resource_mut::<Multiplayer>()).clear_last_game();
        client.frame(std::time::Duration::from_millis(50));
        assert_eq!(all_healths(client.world_mut()), [999]);
    }
    let world = client.world();
    assert!(old.iter().all(|e| world.get_entity(*e).is_err()));
    assert!(world.resource::<NetworkIds>().is_empty());
}

#[test]
fn a_code_owned_game_can_clear_its_old_replicas_and_rejoin_on_the_same_app() {
    let mut first = Party::new(LinkConditions::default(), code_host(&[101, 102]));
    let mut client = code_owned_game();
    client
        .init_resource::<EndedGames>()
        .add_systems(FixedTick, note_endings);
    let guest = first.join("ann", client);
    first.arrive();
    first.run(10);
    let world = first.world(guest);
    let local = world.spawn(Health(999)).id();
    let old = replica_healths(world);
    assert_eq!(
        old.iter()
            .map(|(_, h)| *h)
            .collect::<std::collections::BTreeSet<_>>(),
        std::collections::BTreeSet::from([101, 102])
    );
    assert_eq!(old.len(), 2);
    first.world(0).resource_mut::<Multiplayer>().leave();
    first.run(30);
    let world = first.world(guest);
    assert_eq!(world.resource::<EndedGames>().0, ["the host left"]);
    assert_eq!(*world.resource::<Role>(), Role::Standalone);
    // The engine keeps the previous scene until the game closes it;
    // this game owns its entities in code, not in a scene file.
    assert_eq!(replica_healths(world), old);
    let mut q = world.query_filtered::<Entity, With<Replica>>();
    let gone: Vec<_> = q.iter(world).collect();
    for entity in &gone {
        world.despawn(*entity);
    }
    for (id, _) in old {
        assert_eq!(world.resource::<NetworkIds>().get(NetworkId(id)), None);
    }
    let client = first.apps.pop().unwrap();
    drop(first);
    let mut second = Party::new(LinkConditions::default(), code_host(&[201]));
    let guest = second.join("ann", client);
    second.arrive();
    second.run(30);
    let world = second.world(guest);
    assert_eq!(*world.resource::<Role>(), Role::Client);
    assert!(world.resource::<Multiplayer>().is_joined());
    assert!(!world.resource::<Multiplayer>().is_joining());
    assert_eq!(world.resource::<Multiplayer>().problem(), None);
    assert_eq!(world.resource::<EndedGames>().0, ["the host left"]);
    assert_eq!(world.get::<Health>(local), Some(&Health(999)));
    let seen = replica_healths(world);
    assert_eq!(seen.iter().map(|(_, h)| *h).collect::<Vec<_>>(), [201]);
    let new = world
        .resource::<NetworkIds>()
        .get(NetworkId(seen[0].0))
        .unwrap();
    assert!(!gone.contains(&new));
    assert_eq!(world.get::<Health>(new), Some(&Health(201)));
    assert!(world.resource::<NetworkIds>().duplicates().is_empty());
}
