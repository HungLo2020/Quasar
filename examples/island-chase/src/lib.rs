//! A small 2D game whose world is `scenes/island.scene.json`: the map, what
//! is solid, the warden that hunts you, the campfire and the mood of the
//! swamp are all components in it. What is left for code are the rules.
use quasar::math::Vec3;
use quasar::prelude::*;
use quasar::scene::{AssetFiles, Scene};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Walks where the keys say.
#[derive(Component, Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Player {
    pub speed: f32,
}

/// Hunts the player as soon as it sees them, and goes home when it doesn't.
#[derive(Component, Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Warden {
    /// How far.
    pub sees: f32,
}

/// Something to find.
#[derive(Component, Clone, Debug, Default, Serialize, Deserialize)]
pub struct Beacon {}

/// Where it was when the game began.
#[derive(Component, Clone, Copy, Debug)]
pub struct Home(pub Vec3);

/// How the quest is going.
#[derive(Resource, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Quest {
    pub found: u32,
    /// How often the warden caught the player.
    pub caught: u32,
    pub won: bool,
}

/// The game, without its scene.
#[derive(Clone)]
pub struct IslandChase;

impl Plugin for IslandChase {
    fn build(&self, app: &mut App) {
        app.add_plugins(ComponentsPlugin)
            .insert_resource(AssetRoot::folder(assets()))
            .add_plugins((
                PhysicsPlugin::two_d(),
                NavigationPlugin,
                StandardRenderPlugin::default(),
            ))
            .init_resource::<Quest>()
            .add_systems(Startup, remember_home)
            .add_systems(FixedTick, (walk, hunt, find, win).chain())
            .add_systems(PostTick, step_dust);
        app.set_clock(Clock::new(60.0, 8));
        app.world_mut()
            .resource_mut::<TypeRegistry>()
            .register_component::<Player>()
            .with_default::<Player>()
            .register_component::<Warden>()
            .with_default::<Warden>()
            .register_component::<Beacon>()
            .with_default::<Beacon>();
    }
}

/// The maps and pictures, shared with the Tilequest example.
pub fn assets() -> PathBuf {
    PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../tilequest/assets"))
}

/// The game with its scene loaded.
pub fn app() -> Result<App, String> {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/scenes/island.scene.json");
    let text = std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?;
    let scene = Scene::from_text(&text).map_err(|e| format!("{path}: {e}"))?;
    let mut app = App::new();
    app.add_plugins(IslandChase);
    quasar::scene::ecs::instantiate(app.world_mut(), &scene, &AssetFiles::folder(assets()))
        .map_err(|e| e.to_string())?;
    Ok(app)
}

type JustPlayers = (With<Player>, Without<Warden>);
type Walkers = Or<(With<Player>, With<Warden>)>;

fn remember_home(walkers: Query<(Entity, &Transform), Walkers>, mut commands: Commands) {
    for (entity, place) in &walkers {
        commands.entity(entity).insert(Home(place.translation));
    }
}

/// An `Agent` on the player walks by itself: the tests play that way.
fn walk(
    input: Res<Input>,
    mut players: Query<(&mut Character, &mut Sprite, &mut Animation, &Player), Without<Agent>>,
) {
    let held = |keys: [Key; 2]| f32::from(keys.iter().any(|k| input.0.held(*k)));
    let x = held([Key::KeyD, Key::ArrowRight]) - held([Key::KeyA, Key::ArrowLeft]);
    let y = held([Key::KeyW, Key::ArrowUp]) - held([Key::KeyS, Key::ArrowDown]);
    for (mut character, mut sprite, mut animation, player) in &mut players {
        character.walk = Vec3::new(x, y, 0.0).normalize_or_zero() * player.speed;
        if x != 0.0 {
            sprite.flip_x = x < 0.0;
        }
        animation.play(if x != 0.0 || y != 0.0 {
            "walk"
        } else {
            "stand"
        });
    }
}

/// The sheet says in which frame a foot comes down.
fn step_dust(
    mut events: MessageReader<AnimationEvent>,
    places: Query<&Transform>,
    mut commands: Commands,
) {
    for step in events.read().filter(|e| e.event == "step") {
        if let Ok(place) = places.get(step.entity) {
            let feet = place.translation - Vec3::Y * 0.4;
            let dust = Particles::once("effects/dust.particles.json");
            commands.spawn((dust, Transform::from_translation(feet)));
        }
    }
}

type Wardens<'a> = (
    &'a mut Transform,
    &'a mut Agent,
    &'a AgentState,
    &'a mut Animation,
    &'a Warden,
    &'a Home,
);

fn hunt(
    mut quest: ResMut<Quest>,
    mut wardens: Query<Wardens>,
    mut players: Query<(&mut Transform, &Home), JustPlayers>,
) {
    for (mut warden, mut agent, state, mut animation, sight, den) in &mut wardens {
        let walks = state.velocity.length() > 0.1;
        animation.play(if walks { "walk" } else { "stand" });
        for (mut player, camp) in &mut players {
            let distance = warden.translation.distance(player.translation);
            if distance < 0.8 {
                quest.caught += 1;
                player.translation = camp.0;
                warden.translation = den.0;
            } else if distance < sight.sees {
                // Finding a way around walls and water is up to the agent.
                agent.follow("player");
            } else {
                agent.go_to(den.0);
            }
        }
    }
}

fn find(
    mut quest: ResMut<Quest>,
    beacons: Query<(Entity, &Transform, &Touching), With<Beacon>>,
    players: Query<(), With<Player>>,
    mut labels: Query<(&Name, &mut UiLabel)>,
    mut gates: Query<(&Name, &mut Sprite)>,
    mut commands: Commands,
) {
    for (beacon, place, touching) in &beacons {
        if !touching.iter().any(|e| players.contains(*e)) {
            continue;
        }
        quest.found += 1;
        commands.entity(beacon).despawn();
        commands.spawn((Particles::once("effects/beacon.particles.json"), *place));
        let left = beacons.iter().count() as u32 - 1;
        let text = match left {
            0 => "Go to the gate!".to_owned(),
            _ => format!("Beacons: {} of {}", quest.found, quest.found + left),
        };
        for (_, mut label) in labels.iter_mut().filter(|(n, _)| n.as_str() == "quest") {
            label.text = text.clone();
        }
        for (_, mut gate) in gates.iter_mut().filter(|(n, _)| n.as_str() == "gate") {
            if left == 0 {
                gate.image = "sprites/gate-open.png".into();
            }
        }
        // One a tick keeps the count right.
        return;
    }
}

fn win(
    mut quest: ResMut<Quest>,
    beacons: Query<(), With<Beacon>>,
    gates: Query<(&Name, &Touching)>,
    players: Query<(), With<Player>>,
    mut labels: Query<(&Name, &mut UiLabel)>,
) {
    let at_gate = gates
        .iter()
        .filter(|(n, _)| n.as_str() == "gate")
        .any(|(_, touching)| touching.iter().any(|e| players.contains(*e)));
    if quest.won || !at_gate || !beacons.is_empty() {
        return;
    }
    quest.won = true;
    for (_, mut label) in labels.iter_mut().filter(|(n, _)| n.as_str() == "quest") {
        label.text = "You made it!".into();
    }
}
