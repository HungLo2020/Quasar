//! A small house to walk through, to see what light does: the sun through
//! the open side, the sky, two lamps, and what bounces between the walls.
//!
//! All of the light is in `scenes/house.scene.json`, and what things are made
//! of is in `assets/materials`. The code here walks, works the lamps and the
//! shutter, and turns parts of the light off to compare.
use quasar::input::{Button, GamepadAxis, MouseButton};
use quasar::math::{Quat, Vec3};
use quasar::prelude::*;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// How far to the side the shutter is when it is open, and when it is shut.
const SHUTTER: [f32; 2] = [6.3, 0.0];

/// Who walks around.
#[derive(Component, Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Walker {
    /// Where they look: around and up, in radians.
    pub turn: f32,
    pub up: f32,
}

/// A lamp that can be switched.
#[derive(Component, Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Lamp {
    /// Its light's intensity when it is on.
    pub power: f32,
    pub off: bool,
}

/// Slides in front of the open side of the room.
#[derive(Component, Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Shutter {
    pub shut: bool,
}

/// Parts of the light that are turned off, to see what they do (a resource).
#[derive(Resource, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Without {
    pub bounced: bool,
    pub occlusion: bool,
    pub screen: bool,
    pub probes: bool,
    /// The classic look, without any of it.
    pub all: bool,
}

impl Without {
    /// The parts in a list such as `bounced,screen`.
    pub fn parse(list: &str) -> Result<Self, String> {
        let mut out = Self::default();
        for name in list.split(',') {
            *(match name.trim() {
                "bounced" => &mut out.bounced,
                "occlusion" => &mut out.occlusion,
                "screen" => &mut out.screen,
                "probes" => &mut out.probes,
                "all" => &mut out.all,
                _ => return Err(format!("no part of the light is called {name:?}")),
            }) = true;
        }
        Ok(out)
    }
}

/// The house.
#[derive(Clone, Copy, Default)]
pub struct Sunroom;

impl Plugin for Sunroom {
    fn build(&self, app: &mut App) {
        let folder = Path::new(env!("CARGO_MANIFEST_DIR"));
        app.add_plugins((
            ComponentsPlugin::default(),
            ScenesPlugin::new(folder.join("scenes")),
        ))
        .insert_resource(AssetRoot(assets()))
        .init_resource::<Without>()
        .add_plugins((PhysicsPlugin::three_d(), StandardRenderPlugin::default()))
        .add_systems(
            Frame,
            (look, walk, switch, slide, compare, apply, tell).chain(),
        );
        app.world_mut()
            .resource_mut::<TypeRegistry>()
            .register_component::<Walker>()
            .with_default::<Walker>()
            .register_component::<Lamp>()
            .with_default::<Lamp>()
            .register_component::<Shutter>()
            .with_default::<Shutter>();
    }
}

pub fn assets() -> PathBuf {
    PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/assets"))
}

/// The house, open to walk in.
pub fn app() -> Result<App, String> {
    let mut app = App::new();
    app.add_plugins(Sunroom);
    quasar::systems::scenes::open_now(app.world_mut(), "house")?;
    Ok(app)
}

/// Places to look from: where the walker stands, and where they look.
const PLACES: &[(&str, Vec3, [f32; 2])] = &[
    ("room", Vec3::new(3.9, 1.05, 3.1), [0.72, -0.12]),
    ("floor", Vec3::new(0.6, 1.05, 3.2), [0.35, -0.42]),
    ("store", Vec3::new(8.2, 1.05, 3.2), [0.35, -0.1]),
    ("terrace", Vec3::new(1.5, 1.05, 10.2), [0.25, 0.0]),
];

/// Puts the walker at one of the places `room`, `floor`, `store` and
/// `terrace`.
pub fn go(app: &mut App, place: &str) -> Result<(), String> {
    let found = PLACES.iter().find(|(name, ..)| *name == place);
    let (_, at, [turn, up]) = found.ok_or_else(|| format!("there is no place {place:?}"))?;
    let world = app.world_mut();
    let mut walkers = world.query::<(&mut Transform, &mut Walker)>();
    for (mut transform, mut walker) in walkers.iter_mut(world) {
        transform.translation = *at;
        (walker.turn, walker.up) = (*turn, *up);
    }
    Ok(())
}

pub fn set_hour(app: &mut App, hour: f32) {
    let world = app.world_mut();
    for mut day in world.query::<&mut DayTime>().iter_mut(world) {
        day.hour = hour;
    }
}

/// Lets everything get to its place, for a picture.
pub fn settle(app: &mut App) {
    let tick = app.world().resource::<Clock>().step_duration();
    for _ in 0..10 {
        app.frame(tick);
    }
}

/// `Frame`: looks around, and holds on to the mouse once it was clicked.
fn look(
    input: Res<Input>,
    time: Res<FrameTime>,
    mut requests: Option<ResMut<WindowRequests>>,
    mut walkers: Query<(&mut Walker, &Children)>,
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
    let seconds = time.delta.as_secs_f32();
    let stick = |axis| input.gamepad_axis(axis) * 2.5 * seconds;
    for (mut walker, children) in &mut walkers {
        let turn = x as f32 * 0.0022 + stick(GamepadAxis::RightStickX);
        let up = stick(GamepadAxis::RightStickY) - y as f32 * 0.0022;
        if turn != 0.0 || up != 0.0 {
            walker.turn = (walker.turn - turn) % std::f32::consts::TAU;
            walker.up = (walker.up + up).clamp(-1.5, 1.5);
        }
        let to = Quat::from_rotation_y(walker.turn) * Quat::from_rotation_x(walker.up);
        for child in children {
            if let Ok(mut camera) = cameras.get_mut(*child) {
                camera.rotation = to;
            }
        }
    }
}

/// `Frame`: walks.
fn walk(input: Res<Input>, mut walkers: Query<(&Walker, &mut Character)>) {
    let input = &input.0;
    let held = |k: Key| f32::from(input.held(k));
    let side = held(Key::KeyD) - held(Key::KeyA) + input.gamepad_axis(GamepadAxis::LeftStickX);
    let ahead = held(Key::KeyW) - held(Key::KeyS) + input.gamepad_axis(GamepadAxis::LeftStickY);
    for (walker, mut character) in &mut walkers {
        let way = Quat::from_rotation_y(walker.turn) * Vec3::new(side, 0.0, -ahead);
        character.walk = way.clamp_length_max(1.0) * 2.8;
    }
}

/// `Frame`: E switches the nearest lamp.
fn switch(
    input: Res<Input>,
    walkers: Query<&GlobalTransform, With<Walker>>,
    mut lamps: Query<(&mut Lamp, &mut Light, &GlobalTransform, &Children)>,
    mut bulbs: Query<&mut Mesh>,
) {
    if !input.0.pressed(Key::KeyE) {
        return;
    }
    let Some(me) = walkers.iter().next().map(GlobalTransform::translation) else {
        return;
    };
    let near = lamps.iter_mut().min_by(|a, b| {
        let far = |at: &GlobalTransform| at.translation().distance(me);
        far(a.2).total_cmp(&far(b.2))
    });
    if let Some((mut lamp, mut light, _, children)) = near {
        lamp.off = !lamp.off;
        let on = f32::from(!lamp.off);
        light.intensity = lamp.power * on;
        for child in children {
            if let Ok(mut mesh) = bulbs.get_mut(*child)
                && mesh.shape == Shape::Sphere
            {
                mesh.emissive = [4.0 * on, 2.9 * on, 1.7 * on];
            }
        }
    }
}

/// `Frame`: Q works the shutter, and T held lets the time pass.
fn slide(
    input: Res<Input>,
    time: Res<FrameTime>,
    mut shutters: Query<(&mut Shutter, &mut Transform)>,
    mut days: Query<&mut DayTime>,
) {
    let seconds = time.delta.as_secs_f32();
    for (mut shutter, mut at) in &mut shutters {
        if input.0.pressed(Key::KeyQ) {
            shutter.shut = !shutter.shut;
        }
        let to = SHUTTER[usize::from(shutter.shut)];
        let step = 3.0 * seconds;
        let x = at.translation.x;
        if x != to {
            at.translation.x = x + (to - x).clamp(-step, step);
        }
    }
    if input.0.held(Key::KeyT) {
        for mut day in &mut days {
            day.skip(2.0 * seconds);
        }
    }
}

/// `Frame`: 1 to 5 turn parts of the light off and on.
fn compare(input: Res<Input>, mut without: ResMut<Without>) {
    let mut now = *without;
    for (key, part) in [
        (Key::Digit1, &mut now.bounced),
        (Key::Digit2, &mut now.occlusion),
        (Key::Digit3, &mut now.screen),
        (Key::Digit4, &mut now.probes),
        (Key::Digit5, &mut now.all),
    ] {
        *part ^= input.0.pressed(key);
    }
    without.set_if_neq(now);
}

/// What a [`Lighting3d`] is when all of it is off: put away.
#[derive(Component, Clone, Copy)]
struct Away(Lighting3d);

/// `Frame`: changes the components as [`Without`] says.
#[allow(clippy::type_complexity)]
fn apply(
    without: Res<Without>,
    mut lights: Query<
        (Entity, Option<&mut Lighting3d>, Option<&Away>),
        Or<(With<Lighting3d>, With<Away>)>,
    >,
    mut bounced: Query<&mut BouncedLight>,
    mut probes: Query<&mut ReflectionProbe>,
    mut commands: Commands,
) {
    if !without.is_changed() {
        return;
    }
    let amount = |off: bool| f32::from(!off);
    for (entity, lighting, away) in &mut lights {
        let now = match (&lighting, away) {
            (Some(lighting), _) => **lighting,
            (None, Some(away)) => away.0,
            (None, None) => continue,
        };
        let now = Lighting3d {
            occlusion: amount(without.occlusion),
            screen_reflections: amount(without.screen),
            ..now
        };
        let mut entity = commands.entity(entity);
        if without.all {
            entity.insert(Away(now)).remove::<Lighting3d>();
        } else {
            entity.insert(now).remove::<Away>();
        }
    }
    for mut light in &mut bounced {
        light.strength = amount(without.bounced);
    }
    for mut probe in &mut probes {
        probe.strength = amount(without.probes);
    }
}

/// `Frame`: says what is on.
fn tell(without: Res<Without>, mut labels: Query<(&Name, &mut UiLabel)>) {
    let on = |off: bool| if off { "off" } else { "on" };
    let text = format!(
        "1 bounced light {}   2 darker corners {}   3 reflections on the screen {}   4 reflections of the rooms {}   5 all of it {}",
        on(without.bounced),
        on(without.occlusion),
        on(without.screen),
        on(without.probes),
        on(without.all),
    );
    for (name, mut label) in &mut labels {
        if name.as_str() == "parts" && label.text != text {
            label.text.clone_from(&text);
        }
    }
}
