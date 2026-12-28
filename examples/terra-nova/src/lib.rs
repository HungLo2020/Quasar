//! A bare planet that turns green. Machines make it more alive; one number,
//! `life`, goes up with them and down without, and the sky, the weather, the
//! sea, the ground and the plants follow it.
//!
//! The planet, the sky and the player are in `scenes/planet.scene.json`. What
//! `life` changes, and when, is in `assets/planet.values.json`; the kinds of
//! ground, plants and weather are in files beside it. [`land`] is the shape of the
//! hills. The code here has what is left: walking, flying, digging out
//! crystals, felling trees, and putting down machines and rafts.
pub mod land;
pub mod measure;
pub mod values;
pub mod weather;

use quasar::input::{Button, GamepadAxis, GamepadButton, MouseButton};
use quasar::math::{Quat, Vec3};
use quasar::prelude::*;
use quasar::terrain::TerrainShape;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::Duration;
use values::*;
use weather::*;

/// How far the hands reach.
const REACH: f32 = 6.0;
/// What a machine costs.
pub const MACHINE: u32 = 4;
/// Machines that make the planet as green as it gets.
pub const ENOUGH: u32 = 5;
/// How many seconds they take for it.
pub const SECONDS: f64 = 300.0;
/// What a raft costs.
pub const RAFT: u32 = 2;
/// The slot that games are saved in.
pub const SLOT: &str = "planet";

/// Who plays.
#[derive(Component, Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Player {
    /// Where they look: around and up, in radians.
    pub turn: f32,
    pub up: f32,
    pub flies: bool,
    pub crystals: u32,
    pub wood: u32,
}

/// Makes the planet more alive.
#[derive(Component, Clone, Debug, Default, Serialize, Deserialize)]
pub struct Machine {}

/// A machine's head, which turns.
#[derive(Component, Clone, Debug, Default, Serialize, Deserialize)]
pub struct Head {}

/// The game.
#[derive(Clone, Default)]
pub struct TerraNova {
    /// Where games are saved. Without a folder they aren't.
    pub saves: Option<PathBuf>,
}

impl Plugin for TerraNova {
    fn build(&self, app: &mut App) {
        let scenes = Path::new(env!("CARGO_MANIFEST_DIR")).join("scenes");
        app.add_plugins((ComponentsPlugin, ScenesPlugin::new(scenes)))
            .insert_resource(AssetRoot::folder(assets()))
            .add_plugins((PhysicsPlugin::three_d(), StandardRenderPlugin::default()))
            .insert_resource(
                ValueRules::read(&assets().join("planet.values.json")).expect("the values"),
            )
            .insert_resource(
                WeatherKinds::read(&assets().join("weather.json")).expect("the weather"),
            )
            .add_plugins((ValuesPlugin, WeatherPlugin))
            // Grass shimmers with anything less.
            .insert_resource(EdgeSmoothing::Temporal)
            .add_systems(Frame, (look, ride, drive, walk, act, hurry, tell).chain())
            .add_systems(FixedTick, (enliven, spin))
            .add_systems(TickEnd, arrive);
        app.set_clock(Clock::new(60.0, 8));
        let world = app.world_mut();
        world
            .resource_mut::<TerrainGenerators>()
            .add("planet", |t: &Terrain| land::Planet::new(t.seed));
        world
            .resource_mut::<TypeRegistry>()
            .register_component::<Player>()
            .with_default::<Player>()
            .register_component::<Machine>()
            .with_default::<Machine>()
            .register_component::<Head>()
            .with_default::<Head>();
        if let Some(folder) = &self.saves {
            app.add_plugins(SavesPlugin::new(folder).keeping(3));
            let mut saves = app.world_mut().resource_mut::<Saves>();
            saves.autosave = Some(Duration::from_secs(60));
        }
    }
}

pub fn assets() -> PathBuf {
    PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/assets"))
}

/// The game on its planet: the saved one, if there is one.
pub fn app(game: TerraNova) -> Result<App, String> {
    let saves = game.saves.is_some();
    let mut app = App::new();
    app.add_plugins(game);
    let world = app.world_mut();
    if saves {
        let mut saves = world.resource_mut::<Saves>();
        if !saves.list().is_empty() {
            quasar::systems::saves::load_now(world, SLOT)?;
            return Ok(app);
        }
        saves.start(SLOT, "Terra Nova");
    }
    quasar::systems::scenes::open_now(world, "planet")?;
    Ok(app)
}

/// A place to begin: low land beside a basin.
pub fn home(land: &land::Planet) -> Vec3 {
    let mut best = (f32::MAX, Vec3::ZERO);
    for ring in 0..60 {
        for step in 0..24 {
            let (sin, cos) = (step as f32 / 24.0 * std::f32::consts::TAU).sin_cos();
            let far = ring as f32 * 60.0;
            let (x, z) = (cos * far, sin * far);
            let here = land.height(x, z);
            let steep =
                (land.height(x + 6.0, z) - here).abs() + (land.height(x, z + 6.0) - here).abs();
            // There is water somewhere near later on.
            let low = (0..8).map(|i| {
                let (sin, cos) = (i as f32 / 8.0 * std::f32::consts::TAU).sin_cos();
                land.height(x + cos * 70.0, z + sin * 70.0)
            });
            let low = low.fold(f32::MAX, f32::min);
            let bad = (here - 9.0).abs() + steep * 3.0 + (low + 6.0).max(0.0) * 2.0 + far * 0.004;
            if bad < best.0 {
                best = (bad, Vec3::new(x, here + 1.0, z));
            }
        }
    }
    best.1
}

/// Puts the player on the ground, except in a game that was loaded.
fn arrive(
    mut ready: MessageReader<SceneReady>,
    lands: Query<&Terrain>,
    mut players: Query<(&mut Transform, &mut Player), Without<Vehicle>>,
    mut rovers: Query<&mut Transform, With<Vehicle>>,
) {
    if ready.read().filter(|s| !s.loaded).count() == 0 {
        return;
    }
    let Some(land) = lands.iter().next().map(|t| land::Planet::new(t.seed)) else {
        return;
    };
    let home = home(&land);
    for (mut at, mut player) in &mut players {
        at.translation = home;
        // Towards the lowest ground: the sea to be.
        let ways = (0..16).map(|i| i as f32 / 16.0 * std::f32::consts::TAU);
        let low = |turn: f32| {
            let way = home + forward(turn, 0.0) * 120.0;
            land.height(way.x, way.z)
        };
        player.turn = ways
            .min_by(|a, b| low(*a).total_cmp(&low(*b)))
            .unwrap_or(0.0);
        for mut rover in &mut rovers {
            let ahead = forward(player.turn, 0.0);
            let there = home + ahead * 4.0 + ahead.cross(Vec3::Y) * 3.0;
            let up = land.height(there.x, there.z) + 1.5;
            rover.translation = Vec3::new(there.x, up, there.z);
            rover.rotation = Quat::from_rotation_y(player.turn);
        }
    }
}

fn forward(turn: f32, up: f32) -> Vec3 {
    Quat::from_rotation_y(turn) * Quat::from_rotation_x(up) * Vec3::NEG_Z
}

// ── What the player does ───────────────────────────────────────────────

/// `Frame`: looks around, and holds on to the mouse once it was clicked.
fn look(
    input: Res<Input>,
    time: Res<FrameTime>,
    mut requests: Option<ResMut<WindowRequests>>,
    mut players: Query<(&mut Player, &Children)>,
    mut cameras: Query<&mut Transform, With<Camera>>,
) {
    let input = &input.0;
    if let Some(requests) = &mut requests {
        if input.button_pressed(Button::Mouse(MouseButton::Left)) {
            requests.capture_cursor(true);
        } else if input.pressed(Key::Escape) {
            requests.capture_cursor(false);
        }
    }
    let (x, y) = input.relative_motion();
    let stick = |a| input.gamepad_axis(a);
    let seconds = time.delta.as_secs_f32();
    let turn = x as f32 * 0.0022 + stick(GamepadAxis::RightStickX) * 2.5 * seconds;
    let up = y as f32 * 0.0022 - stick(GamepadAxis::RightStickY) * 1.8 * seconds;
    for (mut player, children) in &mut players {
        if turn != 0.0 || up != 0.0 {
            player.turn = (player.turn - turn) % std::f32::consts::TAU;
            player.up = (player.up - up).clamp(-1.5, 1.5);
        }
        let to = Quat::from_rotation_y(player.turn) * Quat::from_rotation_x(player.up);
        for child in children {
            if let Ok(mut camera) = cameras.get_mut(*child)
                && camera.rotation != to
            {
                camera.rotation = to;
            }
        }
    }
}

/// `Frame`: gets into the rover that is near, and out again.
fn ride(
    input: Res<Input>,
    players: Query<(Entity, &GlobalTransform, Option<&Sitting>), With<Player>>,
    seats: Query<(Entity, &GlobalTransform), With<Seat>>,
    mut vehicles: Query<&mut Vehicle>,
    mut cameras: Query<(&mut Camera, Has<ChaseCamera>)>,
    mut commands: Commands,
) {
    if input.0.pressed(Key::KeyG)
        || input
            .0
            .button_pressed(Button::Gamepad(GamepadButton::RightStick))
    {
        for (me, at, sitting) in &players {
            if sitting.is_some() {
                commands.entity(me).remove::<Sitting>();
                for mut vehicle in &mut vehicles {
                    (vehicle.throttle, vehicle.steer, vehicle.brake) = (0.0, 0.0, 1.0);
                }
                continue;
            }
            let far = |s: &GlobalTransform| s.translation().distance(at.translation());
            let near = seats.iter().filter(|(_, s)| far(s) < REACH);
            if let Some((seat, _)) = near.min_by(|a, b| far(a.1).total_cmp(&far(b.1))) {
                commands.entity(me).insert(Sitting(seat));
            }
        }
    }
    // Outside one sees with one's own eyes.
    let rides = players.iter().any(|(.., sitting)| sitting.is_some());
    for (mut camera, chases) in &mut cameras {
        if camera.active != (chases == rides) {
            camera.active = chases == rides;
        }
    }
}

/// `Frame`: drives what the player sits in.
fn drive(
    input: Res<Input>,
    players: Query<&Sitting, With<Player>>,
    above: Query<&ChildOf>,
    mut vehicles: Query<&mut Vehicle>,
) {
    let input = &input.0;
    let held = |k: Key| f32::from(input.held(k));
    for sitting in &players {
        let Ok(vehicle) = above.get(sitting.0).map(ChildOf::parent) else {
            continue;
        };
        if let Ok(mut vehicle) = vehicles.get_mut(vehicle) {
            let stick = |a| input.gamepad_axis(a);
            vehicle.throttle = held(Key::KeyW) - held(Key::KeyS) + stick(GamepadAxis::LeftStickY);
            vehicle.steer = held(Key::KeyD) - held(Key::KeyA) + stick(GamepadAxis::LeftStickX);
            vehicle.brake = held(Key::Space).max(f32::from(
                input.button_held(Button::Gamepad(GamepadButton::South)),
            ));
        }
    }
}

/// `Frame`: walks, swims and flies.
fn walk(
    input: Res<Input>,
    mut players: Query<(&mut Player, &mut Character, &CharacterState, &InLiquid)>,
) {
    let input = &input.0;
    let held = |k: Key| f32::from(input.held(k));
    let pad = |b| input.button_held(Button::Gamepad(b));
    let side = held(Key::KeyD) - held(Key::KeyA) + input.gamepad_axis(GamepadAxis::LeftStickX);
    let ahead = held(Key::KeyW) - held(Key::KeyS) + input.gamepad_axis(GamepadAxis::LeftStickY);
    let fast = input.held(Key::ShiftLeft) || pad(GamepadButton::LeftStick);
    let rise = input.held(Key::Space) || pad(GamepadButton::South);
    for (mut player, mut character, state, liquid) in &mut players {
        if input.pressed(Key::KeyF) {
            player.flies = !player.flies;
        }
        let swims = liquid.depth > 0.6;
        let up = if player.flies || swims {
            player.up
        } else {
            0.0
        };
        let way = forward(player.turn, up) * ahead
            + forward(player.turn - std::f32::consts::FRAC_PI_2, 0.0) * side;
        let way = way.clamp_length_max(1.0);
        let speed = match (player.flies, fast) {
            (true, false) => 40.0,
            (true, true) => 220.0,
            (false, true) => 10.0,
            (false, false) => 5.0,
        };
        character.gravity = f32::from(!player.flies);
        character.walk = way * speed * if swims { 0.7 } else { 1.0 };
        character.swim = if swims {
            way.y * 3.0 + 2.0 * f32::from(rise)
        } else {
            0.0
        };
        if player.flies {
            character.walk.y += f32::from(rise) * speed;
        } else {
            character.walk.y = 0.0;
            if rise && state.on_ground {
                character.jump = 5.5;
            } else if rise && swims && liquid.depth < 0.75 {
                // Out onto a raft or a shore.
                character.jump = 4.0;
            }
        }
    }
}

/// `Frame`: digs out crystals, fells trees, takes machines back, and puts
/// down machines and rafts.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn act(
    input: Res<Input>,
    physics: Res<Physics>,
    mut players: Query<(Entity, &GlobalTransform, &mut Player)>,
    mut lands: Query<(&TerrainLand, &mut TerrainPlants, &GlobalTransform)>,
    machines: Query<(), With<Machine>>,
    mut commands: Commands,
) {
    let input = &input.0;
    let take = input.button_pressed(Button::Mouse(MouseButton::Left))
        || input.button_pressed(Button::Gamepad(GamepadButton::RightTrigger));
    let build =
        input.pressed(Key::KeyE) || input.button_pressed(Button::Gamepad(GamepadButton::West));
    let raft =
        input.pressed(Key::KeyR) || input.button_pressed(Button::Gamepad(GamepadButton::North));
    if !take && !build && !raft {
        return;
    }
    for (me, at, mut player) in &mut players {
        let eye = at.translation() + Vec3::Y * 0.7;
        let way = forward(player.turn, player.up);
        let hit = physics.cast_ray_where(eye, way, REACH, |e| e != me);
        if take && let Some(hit) = &hit {
            if machines.contains(hit.entity) {
                commands.entity(hit.entity).despawn();
                player.crystals += MACHINE;
            } else if let Ok((land, mut plants, place)) = lands.get_mut(hit.entity) {
                let from = TerrainLand::inside(place, eye);
                let found = plants.cast_ray(land, from, way, hit.distance + 0.5);
                if let Some((plant, _)) = found {
                    match plants.kind(plant.id).map(|k| k.name.as_str()) {
                        Some("crystal") => player.crystals += 1,
                        Some("tree" | "pine") => player.wood += 1,
                        _ => {}
                    }
                    plants.remove(plant.id);
                }
            }
        }
        if build
            && player.crystals >= MACHINE
            && let Some(hit) = hit.as_ref().filter(|h| h.normal.y > 0.7)
        {
            player.crystals -= MACHINE;
            machine(&mut commands, hit.point);
        }
        if raft && player.wood >= RAFT {
            player.wood -= RAFT;
            let ahead = eye + forward(player.turn, 0.0) * 3.0;
            commands.spawn((
                Transform::from_translation(ahead).with_scale(Vec3::new(2.4, 0.5, 3.2)),
                Mesh {
                    color: [0.42, 0.27, 0.14, 1.0],
                    ..Mesh::default()
                },
                Body::default(),
                Collider::default(),
                Floats {
                    density: 0.35,
                    ..Floats::default()
                },
                Persistent,
            ));
        }
    }
}

/// Puts down a machine.
pub fn machine(commands: &mut Commands, at: Vec3) {
    let part = |shape, color| Mesh {
        shape,
        color,
        ..Mesh::default()
    };
    let foot = commands
        .spawn((
            Machine {},
            Transform::from_translation(at + Vec3::Y * 1.4).with_scale(Vec3::new(0.9, 3.0, 0.9)),
            part(Shape::Cylinder, [0.75, 0.77, 0.8, 1.0]),
            Collider::default(),
            Persistent,
        ))
        .id();
    // The foot is scaled, so its parts are scaled back.
    let scaled = |up: f32, size: Vec3| {
        Transform::from_xyz(0.0, up, 0.0).with_scale(size / Vec3::new(0.9, 3.0, 0.9))
    };
    commands.spawn((
        Head {},
        scaled(0.55, Vec3::new(2.6, 0.18, 0.4)),
        part(Shape::Cube, [0.9, 0.55, 0.2, 1.0]),
        ChildOf(foot),
    ));
    commands.spawn((
        scaled(0.62, Vec3::splat(0.55)),
        Mesh {
            emissive: [0.2, 1.6, 1.8],
            ..part(Shape::Sphere, [0.3, 0.9, 1.0, 1.0])
        },
        ChildOf(foot),
    ));
}

/// `Frame`: while T is held, a day takes seconds, and life goes on as fast.
fn hurry(
    input: Res<Input>,
    time: Res<FrameTime>,
    mut air: Query<(&mut DayTime, &mut WorldValues)>,
) {
    if input.0.held(Key::KeyT) {
        for (mut day, mut values) in &mut air {
            let seconds = time.delta.as_secs_f32() * 25.0;
            day.pass(seconds);
            values.pass(f64::from(seconds));
        }
    }
}

// ── What the planet does ───────────────────────────────────────────────

/// How alive the planet gets with so many machines.
pub fn goal(machines: u32) -> f64 {
    f64::from(machines.min(ENOUGH)) / f64::from(ENOUGH)
}

/// `FixedTick`: life goes to where the machines take it, and back without
/// them.
fn enliven(
    machines: Query<(), With<Machine>>,
    mut all: Query<&mut WorldValues>,
    mut last: Local<Option<u32>>,
) {
    let now = machines.iter().count() as u32;
    if *last == Some(now) || all.is_empty() {
        return;
    }
    *last = Some(now);
    for mut values in &mut all {
        let far = (goal(now) - values.get("life")).abs();
        values.go_to("life", goal(now), far * SECONDS);
    }
}

fn spin(clock: Res<Clock>, mut heads: Query<&mut Transform, With<Head>>) {
    let turn = Quat::from_rotation_y(clock.step_duration().as_secs_f32() * 1.5);
    for mut head in &mut heads {
        head.rotation = (turn * head.rotation).normalize();
    }
}

/// `Frame`: what the panel says.
fn tell(
    mut reached: MessageReader<StageReached>,
    players: Query<&Player>,
    air: Query<(&WorldValues, &DayTime)>,
    mut labels: Query<(&Name, &mut UiLabel)>,
    mut bars: Query<&mut UiBar>,
) {
    let mut say = |name: &str, text: String| {
        for (_, mut label) in labels.iter_mut().filter(|(n, _)| n.as_str() == name) {
            if label.text != text {
                label.text.clone_from(&text);
            }
        }
    };
    for stage in reached.read().filter(|s| s.reached) {
        say("stage", stage.stage.clone());
    }
    let Some(((values, time), player)) = air.iter().next().zip(players.iter().next()) else {
        return;
    };
    let minutes = (time.hour * 60.0) as u32;
    say(
        "pack",
        format!(
            "Day {}, {:02}:{:02}   Crystals {}   Wood {}",
            time.day + 1,
            minutes / 60,
            minutes % 60,
            player.crystals,
            player.wood
        ),
    );
    let life = values.get("life") as f32;
    for mut bar in &mut bars {
        if bar.value != life {
            bar.value = life;
        }
    }
}
