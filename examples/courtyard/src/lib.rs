//! A walled yard with two people in it, to see how characters move.
//!
//! Most of it is in files: `scenes/yard.scene.json` has the yard and what the
//! figures do with their bones, `assets/gate.clips.json` opens the gate, and
//! `assets/figures/guard.model.json` lets the guard, who has no clips, use
//! those of the hero. The code here turns keys into speeds, puts feet on the
//! ground and hands on the lever, and sends the guard on their round.
use quasar::components::MovesBone;
use quasar::input::{Button, GamepadAxis, MouseButton};
use quasar::math::{Quat, Vec3};
use quasar::prelude::*;
use quasar::systems::models::{Models, PoseChanges};
use quasar::systems::physics::PhysicsSystems;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Who the keys move.
#[derive(Component, Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Hero {
    /// Seconds since the lever was taken hold of, while it is held.
    pub pulling: Option<f32>,
}

/// Walks from one place to the next one they can get to, and greets who comes close.
#[derive(Component, Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Guard {
    pub round: Vec<[f32; 3]>,
    /// Which place of the round is next.
    pub next: usize,
    /// How long to stay where they are, in seconds.
    pub wait: f32,
    pub greeted: bool,
    /// How long they stay down after someone ran into them, in seconds.
    pub down: f32,
}

/// How many visitors come.
const VISITORS: usize = 24;

/// Goes in and out through the gate.
#[derive(Component, Clone, Copy, Debug)]
pub struct Visitor {
    pub number: usize,
    /// Where they are going.
    pub inside: bool,
}

/// Stands on what is there: the entities called `foot_l`, `foot_r` and
/// `hips` below it move those bones, so that both feet touch the ground.
#[derive(Component, Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Feet {
    /// The bones of the feet.
    pub bones: [String; 2],
    /// How high the ground is below each, and what the hips rest on. They
    /// follow the real one a little later.
    #[serde(skip)]
    ground: Option<[f32; 3]>,
}

impl Default for Feet {
    fn default() -> Self {
        Self {
            bones: ["Foot.L".into(), "Foot.R".into()],
            ground: None,
        }
    }
}

/// The yard.
#[derive(Clone, Copy, Default)]
pub struct Courtyard;

impl Plugin for Courtyard {
    fn build(&self, app: &mut App) {
        let folder = Path::new(env!("CARGO_MANIFEST_DIR"));
        app.add_plugins((ComponentsPlugin, ScenesPlugin::new(folder.join("scenes"))))
            .insert_resource(AssetRoot::folder(assets()))
            .add_plugins((
                PhysicsPlugin::three_d(),
                NavigationPlugin,
                StandardRenderPlugin::default(),
            ))
            .add_systems(Frame, look)
            .add_systems(
                FixedTick,
                (walk, patrol, call_visitors, visit, pull, tumble, open_gate).chain(),
            )
            .add_systems(PostTick, (stand, watch).after(PhysicsSystems));
        app.world_mut()
            .resource_mut::<TypeRegistry>()
            .register_component::<Hero>()
            .with_default::<Hero>()
            .register_component::<Guard>()
            .with_default::<Guard>()
            .register_component::<Feet>()
            .with_default::<Feet>();
    }
}

pub fn assets() -> PathBuf {
    PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/assets"))
}

/// The yard, open to walk in.
pub fn app() -> Result<App, String> {
    let mut app = App::new();
    app.add_plugins(Courtyard);
    quasar::systems::scenes::open_now(app.world_mut(), "yard")?;
    Ok(app)
}

/// Places to look at: where the hero stands and faces, and where the camera
/// looks, in degrees.
const PLACES: &[(&str, Vec3, f32, [f32; 2])] = &[
    ("stairs", Vec3::new(5.2, 0.45, -0.35), 180.0, [60.0, -12.0]),
    ("lever", Vec3::new(2.45, 0.0, -7.2), 180.0, [35.0, -10.0]),
    ("guard", Vec3::new(1.3, 0.0, -3.0), 110.0, [-60.0, -8.0]),
];

/// Puts the hero at `stairs`, the `lever` or the `guard`.
pub fn go(app: &mut App, place: &str) -> Result<(), String> {
    let found = PLACES.iter().find(|(name, ..)| *name == place);
    let (_, at, facing, view) = found.ok_or_else(|| format!("there is no place {place:?}"))?;
    let world = app.world_mut();
    let mut heroes = world.query_filtered::<&mut Transform, With<Hero>>();
    for mut hero in heroes.iter_mut(world) {
        hero.translation = *at;
        hero.rotation = Quat::from_rotation_y(facing.to_radians());
    }
    for mut camera in world.query::<&mut ChaseCamera>().iter_mut(world) {
        (camera.turn, camera.tilt) = (Some(view[0]), view[1]);
    }
    Ok(())
}

/// `Frame`: looks around, and holds on to the mouse once it was clicked.
fn look(
    input: Res<Input>,
    time: Res<FrameTime>,
    mut requests: Option<ResMut<WindowRequests>>,
    mut cameras: Query<&mut ChaseCamera>,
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
    let stick = |axis| input.gamepad_axis(axis) * 140.0 * time.delta.as_secs_f32();
    let left = x as f32 * -0.13 - stick(GamepadAxis::RightStickX);
    let up = y as f32 * -0.13 + stick(GamepadAxis::RightStickY);
    if left != 0.0 || up != 0.0 {
        for mut camera in &mut cameras {
            camera.look_around(left, up);
        }
    }
}

/// `FixedTick`: X makes the hero go limp and get up again. Who runs into the
/// guard throws them over.
fn tumble(
    input: Res<Input>,
    clock: Res<Clock>,
    mut heroes: Query<(&mut Ragdoll, &Character), With<Hero>>,
    mut guards: Query<(&mut Guard, &mut Ragdoll, &mut CharacterState, &Touching), Without<Hero>>,
) {
    if input.0.pressed(Key::KeyX) {
        for (mut ragdoll, _) in &mut heroes {
            ragdoll.limp = !ragdoll.limp;
        }
    }
    for (mut guard, mut ragdoll, mut state, touching) in &mut guards {
        guard.down = (guard.down - clock.step_duration().as_secs_f32()).max(0.0);
        let hit = touching.iter().filter_map(|e| heroes.get(*e).ok());
        if let Some(hero) = hit.map(|(_, h)| h.walk).find(|v| v.length() > 3.0) {
            guard.down = 4.0;
            // They fall as fast as they were thrown.
            state.carried = hero;
        }
        ragdoll.limp = guard.down > 0.0;
    }
}

/// Moves `value` towards `to` by at most `step`.
fn towards(value: f32, to: f32, step: f32) -> f32 {
    value + (to - value).clamp(-step, step)
}

/// Tells an [`Animator`] how fast to go to the right and ahead, but no more
/// than what a body can change in a tick.
fn aim(animator: &mut Animator, to: Vec3, seconds: f32) {
    for (name, to) in [("right", to.x), ("ahead", to.z)] {
        let now = animator.parameters.number(name);
        animator.set(name, towards(now, to, 9.0 * seconds));
    }
}

/// Turns to face `way`, seen from above.
fn face(at: &mut Transform, way: Vec3, seconds: f32) {
    let to = Quat::from_rotation_y(way.x.atan2(way.z));
    at.rotation = at.rotation.rotate_towards(to, 9.0 * seconds);
}

/// `FixedTick`: the keys say how fast to go, and the clips do the walking: see
/// `RootMotion` in the scene.
fn walk(
    input: Res<Input>,
    clock: Res<Clock>,
    cameras: Query<&ChaseCamera>,
    mut heroes: Query<(&Hero, &mut Transform, &mut Animator, &mut Animation)>,
) {
    let input = &input.0;
    let seconds = clock.step_duration().as_secs_f32();
    let held = |k: Key| f32::from(input.held(k));
    let side = held(Key::KeyD) - held(Key::KeyA) + input.gamepad_axis(GamepadAxis::LeftStickX);
    let ahead = held(Key::KeyW) - held(Key::KeyS) + input.gamepad_axis(GamepadAxis::LeftStickY);
    let turn = cameras.iter().next().and_then(|c| c.turn).unwrap_or(0.0);
    let view = Quat::from_rotation_y(turn.to_radians());
    let way = view * Vec3::new(side, 0.0, -ahead).clamp_length_max(1.0);
    for (hero, mut at, mut animator, mut animation) in &mut heroes {
        // The same with one of the scene's mixes of clips, or with motion
        // matching.
        let matching = animation.clip == "match";
        if input.pressed(Key::KeyM) {
            animation.play(if matching { "move" } else { "match" });
        }
        animator.set("turn", 0.0);
        if hero.pulling.is_some() {
            // See `pull`.
        } else if input.held(Key::KeyQ) {
            // Keeps looking ahead and walks sideways and backwards.
            face(&mut at, view * Vec3::NEG_Z, seconds);
            let way = at.rotation.inverse() * way * 1.4;
            aim(&mut animator, Vec3::new(-way.x, 0.0, way.z), seconds);
        } else {
            let fast = if input.held(Key::ShiftLeft) { 4.5 } else { 1.5 };
            if matching {
                // The clips turn too, but not to every direction there is.
                if way != Vec3::ZERO {
                    face(&mut at, way, seconds * 0.1);
                }
                let way = at.rotation.inverse() * way * fast;
                let turn = if way == Vec3::ZERO {
                    0.0
                } else {
                    way.x.atan2(way.z)
                };
                animator.set("right", -way.x);
                animator.set("ahead", way.z);
                animator.set("turn", turn.to_degrees());
                continue;
            }
            if way != Vec3::ZERO {
                face(&mut at, way, seconds);
            }
            aim(&mut animator, Vec3::Z * way.length() * fast, seconds);
        }
    }
}

/// `FixedTick`: the guard's round, and waving to the hero once they are close.
/// [`Agent`] finds the way. What it wants to do only steers the clips, which do
/// the walking.
#[allow(clippy::type_complexity)]
fn patrol(
    clock: Res<Clock>,
    heroes: Query<&Transform, (With<Hero>, Without<Guard>)>,
    mut guards: Query<(
        &mut Guard,
        &mut Transform,
        &mut Animator,
        &mut AnimationLayers,
        &mut Agent,
        &AgentState,
    )>,
) {
    let seconds = clock.step_duration().as_secs_f32();
    for (mut guard, mut at, mut animator, mut layers, mut agent, state) in &mut guards {
        let near = heroes
            .iter()
            .map(|hero| hero.translation - at.translation)
            .find(|way| way.length() < 3.5);
        if let Some(way) = near {
            face(&mut at, way.with_y(0.0), seconds * 0.4);
            aim(&mut animator, Vec3::ZERO, seconds);
            if !guard.greeted {
                guard.greeted = true;
                layers.play_once("r_collar", "Wave");
            }
            continue;
        }
        guard.greeted = false;
        guard.wait -= seconds;
        if guard.wait > 0.0 {
            aim(&mut animator, Vec3::ZERO, seconds);
            continue;
        }
        let Some(goal) = guard.round.get(guard.next) else {
            continue;
        };
        let goal = Vec3::from_array(*goal);
        agent.go_to(goal);
        // As near as they get, if something is in the way.
        let done = match state.status {
            AgentStatus::Arrived => true,
            AgentStatus::Unreachable => state.velocity == Vec3::ZERO,
            _ => false,
        };
        if done && state.goal == goal {
            guard.next = (guard.next + 1) % guard.round.len();
            guard.wait = 2.0;
        }
        if state.velocity != Vec3::ZERO {
            face(&mut at, state.velocity, seconds * 0.5);
        }
        aim(&mut animator, Vec3::Z * state.velocity.length(), seconds);
    }
}

/// Where a visitor stands.
fn place_of(number: usize, inside: bool) -> Vec3 {
    let (column, row) = (number / 2 % 4, number / 8);
    let ahead = if inside { -3.0 } else { -14.5 };
    let back = if inside { 1.7 } else { -1.7 };
    Vec3::new((column as f32 - 1.5) * 1.7, 0.0, ahead + back * row as f32)
}

/// `FixedTick`: visitors go where they were sent. They look where they walk, but
/// turn slowly, and step sideways to let others through.
fn visit(
    clock: Res<Clock>,
    mut visitors: Query<(&mut Transform, &mut Animator, &AgentState), With<Visitor>>,
) {
    let seconds = clock.step_duration().as_secs_f32();
    for (mut at, mut animator, state) in &mut visitors {
        if state.velocity.length() > 0.4 {
            face(&mut at, state.velocity, seconds * 0.3);
        }
        let way = at.rotation.inverse() * state.velocity;
        aim(&mut animator, Vec3::new(-way.x, 0.0, way.z), seconds);
    }
}

/// `FixedTick`: C calls visitors, half of them outside and half in the yard,
/// and sends them to the other side of the gate, all at once.
#[allow(clippy::type_complexity)]
fn call_visitors(
    input: Res<Input>,
    mut commands: Commands,
    guards: Query<(Entity, &Agent, &Children), With<Guard>>,
    parts: Query<Entity, With<MovesBone>>,
    mut visitors: Query<(&mut Visitor, &mut Agent), Without<Guard>>,
) {
    if !input.0.pressed(Key::KeyC) {
        return;
    }
    for (mut visitor, mut agent) in &mut visitors {
        visitor.inside = !visitor.inside;
        agent.go_to(place_of(visitor.number, visitor.inside));
    }
    let Some((guard, agent, children)) = guards.iter().next().filter(|_| visitors.is_empty())
    else {
        return;
    };
    for number in 0..VISITORS {
        let inside = number % 2 == 0;
        // They look and move like the guard.
        let mut guard = commands.entity(guard);
        let mut visitor = guard.clone_and_spawn_with_opt_in(|parts| {
            parts.allow::<(Mesh, Animation, Animator, AnimationLayers, RootMotion)>();
            parts.allow::<(Character, Collider, Feet)>();
        });
        let mut agent = agent.clone();
        agent.speed = 1.2 + 0.05 * (number % 5) as f32;
        agent.priority = 1.0;
        agent.go_to(place_of(number, !inside));
        let at = Transform::from_translation(place_of(number, inside));
        let inside = !inside;
        visitor.insert((Visitor { number, inside }, agent, at));
        let visitor = visitor.id();
        for part in parts.iter_many(children).flatten() {
            let mut part = commands.entity(part);
            part.clone_and_spawn().insert(ChildOf(visitor));
        }
    }
}

/// `FixedTick`: opens the gate for someone who waits at the link there, and lets
/// them go on once it is open. Then nobody needs the link until it is shut.
fn open_gate(
    walkers: Query<(Entity, &AgentState)>,
    mut gates: Query<(&mut Animation, &AnimationState), With<PropertyClips>>,
    mut links: Query<&mut NavLink>,
    mut navigation: ResMut<Navigation>,
) {
    for (mut gate, now) in &mut gates {
        let open = now.clip == "open" && now.finished();
        for (walker, state) in &walkers {
            let Some(on) = state.crossing.filter(|on| on.waits) else {
                continue;
            };
            gate.play_once("open");
            if open {
                navigation.cross(walker);
            }
            if let Ok(mut link) = links.get_mut(on.link) {
                link.enabled = !open;
            }
        }
        if gate.clip == "close" {
            for mut link in links.iter_mut().filter(|link| !link.enabled) {
                link.enabled = true;
            }
        }
    }
}

/// `FixedTick`: E goes to the lever, if it is close, and takes hold of it. The gate's clip moves
/// the lever, and the hand stays on its grip.
fn pull(
    input: Res<Input>,
    clock: Res<Clock>,
    mut heroes: Query<(&mut Hero, &mut Transform, &mut Animator, &Children)>,
    places: Query<(&Name, &GlobalTransform)>,
    mut gates: Query<&mut Animation, With<PropertyClips>>,
    mut bones: Query<(&Name, &mut MovesBone, &mut Transform), Without<Hero>>,
) {
    let find = |name: &str| {
        let found = places.iter().find(|(n, _)| n.as_str() == name);
        found.map(|(_, at)| at.translation())
    };
    let (Some(grip), Some(stand)) = (find("grip"), find("stand")) else {
        return;
    };
    let seconds = clock.step_duration().as_secs_f32();
    for (mut hero, mut at, mut animator, children) in &mut heroes {
        let way = (stand - at.translation).with_y(0.0);
        if input.0.pressed(Key::KeyE) && hero.pulling.is_none() && way.length() < 1.5 {
            hero.pulling = Some(0.0);
        }
        let Some(before) = hero.pulling else { continue };
        if before == 0.0 && way.length() > 0.04 {
            face(&mut at, way, seconds);
            let to = Vec3::Z * (way.length() * 4.0).min(1.5);
            aim(&mut animator, to, seconds);
            continue;
        }
        aim(&mut animator, Vec3::ZERO, seconds);
        let way = (grip - at.translation).with_y(0.0);
        face(&mut at, way, seconds);
        let now = before + seconds;
        hero.pulling = (now < 2.2).then_some(now);
        // Once the hand is there.
        if before < 0.6 && now >= 0.6 {
            for mut gate in &mut gates {
                let open = gate.clip == "open" && gate.playing;
                gate.play_once(if open { "close" } else { "open" });
            }
        }
        for child in children {
            if let Ok((name, mut bone, mut target)) = bones.get_mut(*child)
                && name.as_str() == "hand"
            {
                let place = at.rotation.inverse() * (grip - at.translation);
                // The bone is the wrist, and the palm holds the grip.
                target.translation = place - Vec3::Z * 0.07;
                let weight = (now / 0.6).min((2.2 - now) / 0.5).clamp(0.0, 1.0);
                bone.weight = weight * weight * (3.0 - 2.0 * weight);
            }
        }
    }
}

/// A figure with [`Feet`].
type Walking<'a> = (
    Entity,
    &'a Mesh,
    &'a AnimationState,
    Option<&'a RootMotion>,
    &'a Transform,
    &'a mut Feet,
    &'a Children,
);

/// `PostTick`: finds the ground below each foot, and moves the feet and the
/// hips to stand on it.
fn stand(
    clock: Res<Clock>,
    models: Res<Models>,
    physics: Res<Physics>,
    mut walkers: Query<Walking>,
    mut bones: Query<(&Name, &mut MovesBone, &mut Transform), Without<Feet>>,
) {
    let follow = 1.0 - (-18.0 * clock.step_duration().as_secs_f32()).exp();
    for (entity, mesh, state, motion, at, mut feet, children) in &mut walkers {
        let Shape::Model(file) = &mesh.shape else {
            continue;
        };
        let Ok(model) = models.get(file) else {
            continue;
        };
        // Where the clips put the feet, before anything here moves them.
        let changes = PoseChanges {
            stays: motion.cloned(),
            steps: Vec::new(),
        };
        let pose = model.changed_pose(Some(state), &changes);
        let places = feet.bones.each_ref().map(|bone| {
            let node = model.node(&pose, bone);
            node.map_or(Vec3::ZERO, |m| Vec3::new(m[3][0], m[3][1], m[3][2]))
        });
        let floor = at.translation.y;
        let hits = places.map(|foot| {
            let from = at.translation + at.rotation * foot.with_y(0.55);
            physics.cast_ray_where(from, Vec3::NEG_Y, 1.1, |other| other != entity)
        });
        let [left, right] = hits.map(|hit| hit.map_or(floor, |hit| hit.point.y));
        // The hips go down as far as the lower foot needs.
        let to = [left, right, left.min(right).min(floor)];
        let mut ground = feet.ground.unwrap_or(to);
        for (now, to) in ground.iter_mut().zip(to) {
            *now += (to - *now) * follow;
        }
        feet.ground = Some(ground);
        for child in children {
            let Ok((name, mut bone, mut target)) = bones.get_mut(*child) else {
                continue;
            };
            let i = match name.as_str() {
                "foot_l" => 0,
                "foot_r" => 1,
                "hips" => {
                    target.translation = Vec3::Y * (ground[2] - floor);
                    continue;
                }
                _ => continue,
            };
            // 0 in the scene, so that the editor shows the clips as they are.
            bone.weight = 1.0;
            target.translation = places[i] + Vec3::Y * (ground[i] - floor);
        }
    }
}

/// `PostTick`: figures look at each other when they are close, with the
/// entity called `eyes` below them.
fn watch(
    clock: Res<Clock>,
    people: Query<(Entity, &Transform, &Children), With<Character>>,
    mut bones: Query<(&Name, &mut MovesBone, &mut Transform), Without<Character>>,
) {
    let step = 2.5 * clock.step_duration().as_secs_f32();
    for (me, at, children) in &people {
        let other = people
            .iter()
            .find(|(other, ..)| *other != me)
            .map(|(_, other, _)| at.rotation.inverse() * (other.translation - at.translation))
            .filter(|way| way.length() < 5.0 && way.z > -0.3);
        for child in children {
            if let Ok((name, mut bone, mut target)) = bones.get_mut(*child)
                && name.as_str() == "eyes"
            {
                bone.weight = towards(bone.weight, f32::from(other.is_some()), step);
                if let Some(other) = other {
                    target.translation = other + Vec3::Y * 1.6;
                }
            }
        }
    }
}
