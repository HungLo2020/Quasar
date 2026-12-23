//! A small digging game in a big world seen from the side: find five
//! crystals, and don't let the crawlers or the lava get you.
//!
//! The world, its light and the player are in `scenes/delve.scene.json`. What
//! the tiles are, how they join up, what gives light, what can be climbed and
//! how water and lava flow is in the files in `assets`. [`land`] makes the
//! world. The code here has what is left: digging, placing, and the crawlers.
pub mod items;
pub mod land;
pub mod measure;

use items::*;
use quasar::core::noise::{hash2, unit_f32};
use quasar::input::{Button, GamepadAxis, GamepadButton, MouseButton};
use quasar::math::Vec3;
use quasar::prelude::*;
use quasar::scene::{AssetFiles, Scene};
use quasar::tilemap::Liquid;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::time::Duration;

/// How far away the player can dig and place, in tiles.
const REACH: f32 = 5.5;
/// Slots in the bar at the bottom.
pub const BAR: u32 = 8;
/// Crystals to find.
pub const GOAL: u32 = 5;
const HEARTS: u32 = 5;
/// The map's layers, from the back.
pub const WALLS: usize = 0;
pub const THINGS: usize = 1;
pub const BLOCKS: usize = 2;

/// Who plays.
#[derive(Component, Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Player {
    /// The slot in their hand.
    pub slot: u32,
    pub hearts: u32,
    /// Ticks until something can hurt them again.
    pub safe: u32,
    /// Where they start, and start again.
    #[serde(skip)]
    pub home: Vec3,
}

/// Lives in the dark, and comes for the player.
#[derive(Component, Clone, Debug, Default)]
pub struct Crawler {
    pub hits: u32,
    /// Ticks that it hasn't come any nearer.
    pub bored: u32,
}

/// What the player's hands do in this tick, from keys, mouse or gamepad.
#[derive(Resource, Clone, Debug, Default)]
pub struct Hands {
    pub at: Option<(i32, i32)>,
    pub dig: bool,
    pub place: bool,
    /// How long the tile `digging` has been dug at, in seconds.
    pub dug: f32,
    pub digging: (i32, i32),
}

/// How many crawlers there may be (a resource).
#[derive(Resource, Clone, Copy, Debug)]
pub struct Crawlers {
    pub most: usize,
    /// How far they notice the player.
    pub sees: f32,
}

impl Default for Crawlers {
    fn default() -> Self {
        Self {
            most: 8,
            sees: 45.0,
        }
    }
}

/// The game, without its scene.
#[derive(Clone)]
pub struct Delve;

impl Plugin for Delve {
    fn build(&self, app: &mut App) {
        app.add_plugins(ComponentsPlugin)
            .insert_resource(AssetRoot::folder(assets()))
            .insert_resource(ItemKinds::read(&assets().join("items.json")).expect("the items"))
            .add_plugins((
                PhysicsPlugin::two_d().with_gravity([0.0, -30.0, 0.0]),
                NavigationPlugin,
                StandardRenderPlugin::default(),
            ))
            .init_resource::<Hands>()
            .init_resource::<Crawlers>()
            .add_systems(Startup, begin)
            .add_systems(InputSchedule, carry.after(UiSystems))
            .add_systems(Frame, (walk, choose, aim, tell, show).chain())
            .add_systems(
                FixedTick,
                (
                    (hit, dig, place).chain(),
                    (wash_away, harden),
                    (come, hunt, hurt).chain(),
                ),
            )
            .add_systems(PostTick, pose);
        app.set_clock(Clock::new(60.0, 8));
        let world = app.world_mut();
        world
            .resource_mut::<TileGenerators>()
            .add("delve", land::delve);
        world
            .resource_mut::<TypeRegistry>()
            .register_component::<Player>()
            .with_default::<Player>()
            .register_component::<Inventory>()
            .with_default::<Inventory>();
    }
}

pub fn assets() -> PathBuf {
    PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/assets"))
}

/// The game with its scene loaded.
pub fn app() -> Result<App, String> {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/scenes/delve.scene.json");
    let text = std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?;
    let scene = Scene::from_text(&text).map_err(|e| format!("{path}: {e}"))?;
    let mut app = App::new();
    app.add_plugins(Delve);
    quasar::scene::ecs::instantiate(app.world_mut(), &scene, &AssetFiles::folder(assets()))
        .map_err(|e| e.to_string())?;
    Ok(app)
}

/// `Startup`: the player begins on the ground, wherever the hills have it.
fn begin(worlds: Query<&TileWorld>, mut players: Query<(&mut Transform, &mut Player)>) {
    let Some(world) = worlds.iter().next() else {
        return;
    };
    let land = land::Land::new(world.seed);
    for (mut place, mut player) in &mut players {
        let x = place.translation.x;
        let ground = land.surface(x.floor() as i32);
        place.translation.y = 1.0 - ground as f32;
        player.home = place.translation;
        player.hearts = HEARTS;
    }
}

/// `Frame`: walks, jumps, climbs, swims, and drops through platforms.
fn walk(
    input: Res<Input>,
    mut players: Query<(&mut Character, &CharacterState, &InLiquid), With<Player>>,
) {
    let input = &input.0;
    let held = |k: Key| f32::from(input.held(k));
    let stick = |a: GamepadAxis| {
        let v = input.gamepad_axis(a);
        if v.abs() > 0.3 { v } else { 0.0 }
    };
    let x = held(Key::KeyD) - held(Key::KeyA) + stick(GamepadAxis::LeftStickX);
    let y = held(Key::KeyW) - held(Key::KeyS) + stick(GamepadAxis::LeftStickY);
    let south = Button::Gamepad(GamepadButton::South);
    let jump = input.pressed(Key::Space) || input.button_pressed(south);
    let swim = input.held(Key::Space) || input.button_held(south);
    for (mut character, state, liquid) in &mut players {
        character.walk.x = x.clamp(-1.0, 1.0) * 8.0;
        character.climb = y.clamp(-1.0, 1.0) * 6.0;
        // Down goes down a ladder, or else through a platform.
        character.drop = y < -0.5;
        if jump && (state.on_ground || state.climbing) {
            character.jump = 15.0;
        } else if swim && liquid.depth > 0.4 {
            character.jump = 5.0;
        }
    }
}

/// `Frame`: what is in the hand.
fn choose(
    input: Res<Input>,
    mut players: Query<&mut Player>,
    mut bars: Query<(&Name, &mut UiSlots)>,
) {
    let keys = [
        Key::Digit1,
        Key::Digit2,
        Key::Digit3,
        Key::Digit4,
        Key::Digit5,
        Key::Digit6,
        Key::Digit7,
        Key::Digit8,
    ];
    let pressed = |b| u32::from(input.0.button_pressed(Button::Gamepad(b)));
    let wheel = input.0.scroll_lines().1;
    let next = pressed(GamepadButton::RightBumper) + u32::from(wheel < 0.0);
    let back = pressed(GamepadButton::LeftBumper) + u32::from(wheel > 0.0);
    for mut player in &mut players {
        let slot = keys.iter().position(|k| input.0.pressed(*k));
        let slot = slot.map_or(player.slot, |s| s as u32);
        let slot = (slot + next + (BAR - 1) * back) % BAR;
        if slot != player.slot {
            player.slot = slot;
        }
        for (_, mut bar) in bars.iter_mut().filter(|(n, _)| n.as_str() == "hotbar") {
            if bar.selected != Some(slot) {
                bar.selected = Some(slot);
            }
        }
    }
}

type Map<'a> = (&'a TileMap, &'a TileGrid, &'a GlobalTransform);

/// `Frame`: the tile under the mouse, or where the right stick points.
#[allow(clippy::type_complexity)]
fn aim(
    input: Res<Input>,
    size: Option<Res<WindowSize>>,
    cameras: Query<(&Camera, &GlobalTransform)>,
    maps: Query<Map>,
    players: Query<&GlobalTransform, With<Player>>,
    mut frames: Query<(&Name, &mut Transform, &mut Sprite)>,
    mut hands: ResMut<Hands>,
) {
    let input = &input.0;
    let button =
        |m, p| input.button_held(Button::Mouse(m)) || input.button_held(Button::Gamepad(p));
    hands.dig = button(MouseButton::Left, GamepadButton::RightTrigger);
    hands.place = button(MouseButton::Right, GamepadButton::LeftTrigger);
    let (Some((map, grid, place)), Some(player)) = (maps.iter().next(), players.iter().next())
    else {
        hands.at = None;
        return;
    };
    let me = player.translation();
    let stick = Vec3::new(
        input.gamepad_axis(GamepadAxis::RightStickX),
        input.gamepad_axis(GamepadAxis::RightStickY),
        0.0,
    );
    let size = size.map_or([1280.0, 720.0], |s| {
        [s.width.max(1) as f32, s.height.max(1) as f32]
    });
    let point = if stick.length() > 0.3 {
        Some(me + stick * (REACH - 1.0))
    } else {
        let camera = cameras.iter().next();
        camera
            .zip(input.cursor_physical())
            .map(|((camera, at), (x, y))| camera.ray(at, [x as f32, y as f32], size).0)
    };
    let near = point.filter(|p| (*p - me).truncate().length() < REACH);
    hands.at = near.map(|p| grid.tile_at(map, place, p));
    for (_, mut at, mut sprite) in frames.iter_mut().filter(|(n, ..)| n.as_str() == "aim") {
        if let Some((x, y)) = hands.at {
            at.translation = grid.middle_of(map, place, x, y);
        }
        let busy = if hands.dug > 0.0 { 0.35 } else { 0.15 };
        sprite.tint[3] = if hands.at.is_some() { busy } else { 0.0 };
    }
}

/// `FixedTick`: the pickaxe hits a crawler before it hits a tile.
fn hit(
    mut commands: Commands,
    mut hands: ResMut<Hands>,
    maps: Query<Map>,
    players: Query<(Entity, &Transform), With<Player>>,
    mut crawlers: Query<(Entity, &Transform, &mut Crawler, &mut CharacterState), Without<Player>>,
    mut rest: Local<u32>,
) {
    *rest = rest.saturating_sub(1);
    let (Some((map, grid, place)), Some((_, me)), Some((x, y))) =
        (maps.iter().next(), players.iter().next(), hands.at)
    else {
        return;
    };
    if !hands.dig {
        return;
    }
    let point = grid.middle_of(map, place, x, y);
    let near = |at: Vec3| (at - point).truncate().length();
    let found = crawlers
        .iter_mut()
        .filter(|(_, at, ..)| near(at.translation) < 1.2)
        .min_by(|a, b| near(a.1.translation).total_cmp(&near(b.1.translation)));
    let Some((entity, at, mut crawler, mut state)) = found else {
        return;
    };
    hands.dig = false;
    if *rest > 0 || (at.translation - me.translation).length() > REACH {
        return;
    }
    *rest = 18;
    crawler.hits += 1;
    state.rise = 7.0;
    if crawler.hits >= 3 {
        commands.entity(entity).despawn();
    }
}

/// `FixedTick`: takes away the tile that is dug at for long enough: a thing,
/// or else the block behind it.
fn dig(
    time: Res<Clock>,
    mut hands: ResMut<Hands>,
    mut maps: Query<&mut TileGrid>,
    mut players: Query<&mut Inventory, With<Player>>,
) {
    let (Some(at), true) = (hands.at, hands.dig) else {
        hands.dug = 0.0;
        return;
    };
    if hands.digging != at {
        (hands.digging, hands.dug) = (at, 0.0);
    }
    let Some(mut grid) = maps.iter_mut().next() else {
        return;
    };
    let (x, y) = at;
    let found = [THINGS, BLOCKS].map(|l| (l, grid.tile(l, x, y)));
    let Some((layer, gid)) = found.into_iter().find(|(_, gid)| *gid != 0) else {
        hands.dug = 0.0;
        return;
    };
    hands.dug += time.step_duration().as_secs_f32();
    let needs = grid.property(gid, "time").and_then(|t| t.as_f64());
    if f64::from(hands.dug) < needs.unwrap_or(0.5) {
        return;
    }
    hands.dug = 0.0;
    let item = grid.property(gid, "item").and_then(|i| i.as_str());
    let item = item.map(str::to_owned);
    if !grid.set_tile(layer, x, y, 0).unwrap_or(false) {
        return;
    }
    if let (Some(item), Some(mut items)) = (item, players.iter_mut().next()) {
        items.add(&item);
    }
}

/// `FixedTick`: puts down what is in the hand, where something holds it.
fn place(
    hands: Res<Hands>,
    physics: Res<Physics>,
    mut maps: Query<(&TileMap, &mut TileGrid, &GlobalTransform)>,
    mut players: Query<(&Player, &mut Inventory)>,
    bodies: Query<(), With<Character>>,
) {
    let (Some((x, y)), true) = (hands.at, hands.place) else {
        return;
    };
    let (Some((map, mut grid, at)), Some((player, mut items))) =
        (maps.iter_mut().next(), players.iter_mut().next())
    else {
        return;
    };
    let Some(item) = items.get(player.slot).map(|s| s.item.clone()) else {
        return;
    };
    let block = grid.terrain(&item);
    let things = grid.tilesets().iter().find(|s| s.name == "things");
    let thing = things.and_then(|set| {
        let named = |id: &u32| {
            let item_of = grid.property(set.first_gid + id, "item");
            item_of.and_then(|i| i.as_str()) == Some(item.as_str())
        };
        (0..set.tile_count).find(named).map(|id| set.first_gid + id)
    });
    let (layer, gid) = match (block, thing) {
        (Some(gid), _) => (BLOCKS, gid),
        (None, Some(gid)) => (THINGS, gid),
        _ => return,
    };
    let taken = grid.tile(BLOCKS, x, y) != 0 || grid.tile(THINGS, x, y) != 0;
    let beside = [(-1, 0), (1, 0), (0, -1), (0, 1)];
    let held = grid.tile(WALLS, x, y) != 0
        || beside.iter().any(|(a, b)| {
            [THINGS, BLOCKS]
                .iter()
                .any(|l| grid.tile(*l, x + a, y + b) != 0)
        });
    if taken || !held || (item == "torch" && !grid.liquid(x, y).is_none()) {
        return;
    }
    // Nobody gets walled in.
    let middle = grid.middle_of(map, at, x, y);
    let inside = physics.within_box(middle, Vec3::splat(0.45), Default::default());
    if layer == BLOCKS && inside.iter().any(|e| bodies.contains(*e)) {
        return;
    }
    if grid.set_tile(layer, x, y, gid).unwrap_or(false) {
        items.take(player.slot);
    }
}

/// `FixedTick`: water puts torches out, and lava burns all that stands in it.
fn wash_away(mut reached: MessageReader<LiquidReached>, mut maps: Query<&mut TileGrid>) {
    for m in reached.read() {
        let Ok(mut grid) = maps.get_mut(m.map) else {
            continue;
        };
        let (x, y) = m.at;
        let gid = grid.tile(THINGS, x, y);
        let shines = gid != 0 && grid.property(gid, "light").is_some();
        if shines || (gid != 0 && m.liquid == "lava") {
            let _ = grid.set_tile(THINGS, x, y, 0);
        }
    }
}

/// `FixedTick`: lava that meets water is stone from then on.
fn harden(mut met: MessageReader<LiquidsMet>, mut maps: Query<&mut TileGrid>) {
    for m in met.read() {
        let Ok(mut grid) = maps.get_mut(m.map) else {
            continue;
        };
        let (x, y) = if m.liquid == "lava" { m.at } else { m.other_at };
        let Some(obsidian) = grid.terrain("obsidian") else {
            continue;
        };
        let _ = grid.set_liquid(x, y, Liquid::NONE);
        let _ = grid.set_tile(BLOCKS, x, y, obsidian);
    }
}

/// `FixedTick`: a crawler comes out of the dark, just out of sight.
#[allow(clippy::type_complexity)]
fn come(
    mut commands: Commands,
    settings: Res<Crawlers>,
    maps: Query<Map>,
    players: Query<&Transform, With<Player>>,
    crawlers: Query<(Entity, &Transform, &Crawler), Without<Player>>,
    mut tries: Local<u32>,
) {
    let (Some((map, grid, place)), Some(me)) = (maps.iter().next(), players.iter().next()) else {
        return;
    };
    let me = me.translation;
    let mut count = 0;
    for (entity, at, crawler) in &crawlers {
        let far = (at.translation - me).length();
        // Out of sight, one that found no way makes room for another.
        if far > 90.0 || (far > 26.0 && crawler.bored > 600) {
            commands.entity(entity).despawn();
        } else {
            count += 1;
        }
    }
    if count >= settings.most {
        return;
    }
    *tries += 1;
    let random = |what| unit_f32(hash2(what, *tries as i32, 7));
    let side = if random(1) < 0.5 { -1.0 } else { 1.0 };
    let from = me
        + Vec3::new(
            side * (27.0 + random(2) * 16.0),
            (random(3) - 0.5) * 40.0,
            0.0,
        );
    let (x, y) = grid.tile_at(map, place, from);
    let open = |x, y| !grid.is_solid(x, y) && grid.liquid(x, y).is_none();
    let dark = grid.is_loaded(x, y + 1) && grid.tile(WALLS, x, y) != 0;
    if !dark || !open(x, y) || !open(x, y - 1) || !grid.is_solid(x, y + 1) {
        return;
    }
    let at = grid.middle_of(map, place, x, y);
    commands.spawn(crawler(at));
}

/// A crawler, ready to go.
pub fn crawler(at: Vec3) -> impl Bundle {
    (
        Name::new("crawler"),
        Crawler::default(),
        Transform::from_translation(at),
        Sprite {
            image: "crawler.sprites.json".into(),
            size: [1.0, 0.75],
            smooth: false,
            layer: 2,
            glow: 0.12,
            ..Default::default()
        },
        Animation::default(),
        Collider {
            layer: "crawler".into(),
            ignores: vec!["crawler".into(), "player".into()],
            ..Collider::capsule(0.34, 0.74)
        },
        Character::default(),
        Floats::new(0.8),
        Agent {
            speed: 5.0,
            radius: 0.34,
            height: 0.74,
            jump: 14.0,
            max_drop: 14.0,
            climb: 4.0,
            stop_distance: 0.4,
            ..Default::default()
        },
    )
}

/// `FixedTick`: crawlers that notice the player go there.
fn hunt(
    settings: Res<Crawlers>,
    players: Query<&Transform, With<Player>>,
    mut crawlers: Query<(&Transform, &mut Agent, &AgentState, &mut Crawler)>,
) {
    let Some(me) = players.iter().next() else {
        return;
    };
    for (at, mut agent, state, mut crawler) in &mut crawlers {
        let moves = state.status == AgentStatus::Moving;
        crawler.bored = if moves { 0 } else { crawler.bored + 1 };
        let near = (at.translation - me.translation).length() < settings.sees;
        let target = if near {
            AgentTarget::Entity {
                name: "player".into(),
            }
        } else {
            AgentTarget::None
        };
        if agent.target != target {
            agent.target = target;
        }
    }
}

/// `FixedTick`: crawlers bite and lava burns. Without hearts, the player
/// starts again at home, and keeps what they found.
fn hurt(
    mut players: Query<(&mut Transform, &mut Player, &mut CharacterState, &InLiquid)>,
    crawlers: Query<&Transform, (With<Crawler>, Without<Player>)>,
    mut gamepads: ResMut<Gamepads>,
) {
    for (mut place, mut player, mut state, liquid) in &mut players {
        if player.safe > 0 {
            player.safe -= 1;
            continue;
        }
        let me = place.translation;
        let bitten = crawlers.iter().any(|c| {
            let by = (c.translation - me).abs();
            by.x < 0.75 && by.y < 1.2
        });
        if !bitten && liquid.liquid != "lava" {
            continue;
        }
        player.safe = 60;
        player.hearts = player.hearts.saturating_sub(1);
        state.rise = 8.0;
        gamepads.vibrate(Vibration::new(0.6, Duration::from_millis(250)));
        if player.hearts == 0 {
            player.hearts = HEARTS;
            place.translation = player.home;
        }
    }
}

/// `PostTick`: which way everyone looks, and which clip plays.
fn pose(mut who: Query<(&CharacterState, &mut Sprite, &mut Animation)>) {
    for (state, mut sprite, mut animation) in &mut who {
        let v = state.velocity;
        if v.x.abs() > 0.5 && sprite.flip_x != (v.x < 0.0) {
            sprite.flip_x = v.x < 0.0;
        }
        let clip = match () {
            () if state.climbing => "climb",
            () if !state.on_ground => "jump",
            () if v.x.abs() > 0.5 => "walk",
            () => "stand",
        };
        if animation.clip != clip {
            animation.play(clip);
        }
    }
}

/// `Frame`: the line at the top.
fn tell(
    players: Query<(&Player, &Inventory, &Transform)>,
    mut labels: Query<(&Name, &mut UiLabel)>,
) {
    let Some((player, items, at)) = players.iter().next() else {
        return;
    };
    let found = items.count("crystal");
    let deep = (player.home.y - at.translation.y).max(0.0) as u32;
    let text = if found >= GOAL {
        "You did it! Dig on as long as you like.".to_owned()
    } else {
        format!(
            "Hearts {} of {HEARTS}   Crystals {found} of {GOAL}   {deep} deep",
            player.hearts
        )
    };
    for (_, mut label) in labels.iter_mut().filter(|(n, _)| n.as_str() == "state") {
        if label.text != text {
            label.text.clone_from(&text);
        }
    }
}
