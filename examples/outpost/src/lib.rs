//! A small building game: take wood and stone, make floors, walls and doors
//! of them, and put up a hut.
//!
//! The land and the whole UI are in `scenes/outpost.scene.json`. Items,
//! recipes and pieces are JSON files in `assets`, and each piece is a scene
//! of its own. The code here has what is left: walking, taking, making, and
//! what a piece costs.
pub mod building;
pub mod items;
pub mod slots;

use building::*;
use items::*;
use quasar::input::{Button, GamepadAxis, GamepadButton};
use quasar::math::{Quat, Vec3};
use quasar::prelude::*;
use quasar::scene::{AssetFiles, Scene};
use serde::{Deserialize, Serialize};
use slots::*;
use std::collections::BTreeMap;
use std::path::PathBuf;

/// How far away someone can take, open and build.
const REACH: f32 = 6.0;
/// Slots of the player's inventory in the bar at the bottom.
pub const BAR: u32 = 8;

/// Who plays.
#[derive(Component, Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Player {
    /// The slot in their hand.
    pub slot: u32,
}

/// Gives items when hit: a tree, a rock.
#[derive(Component, Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Source {
    pub item: String,
    pub left: u32,
}

/// Opens and closes, turning around its own place.
#[derive(Component, Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Door {
    pub open: bool,
}

/// Beside an `Inventory`: opens when used.
#[derive(Component, Clone, Debug, Default, Serialize, Deserialize)]
pub struct Chest {}

/// Lies around until someone comes by.
#[derive(Component, Clone, Debug, Default)]
pub struct Loot {
    pub stack: ItemStack,
    /// Ticks before it can be picked up.
    pub rest: u32,
}

/// What it takes to make something.
#[derive(Clone, Debug, Deserialize)]
pub struct Recipe {
    pub makes: u32,
    pub from: BTreeMap<String, u32>,
}

/// By the item it makes.
#[derive(Resource, Clone, Debug, Default, Deserialize)]
#[serde(transparent)]
pub struct Recipes(pub BTreeMap<String, Recipe>);

/// What the player looks at, besides pieces to build.
#[derive(Resource, Clone, Debug, Default, PartialEq, Eq)]
pub enum LookingAt {
    #[default]
    Nothing,
    Source(Entity),
    Door(Entity),
    /// The entity with the `Inventory`.
    Chest(Entity),
}

/// Whose slots are in the menu.
#[derive(Resource, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Menu {
    pub open: bool,
    pub chest: Option<Entity>,
}

/// The game, without its scene.
#[derive(Clone)]
pub struct Outpost;

impl Plugin for Outpost {
    fn build(&self, app: &mut App) {
        app.add_plugins(ComponentsPlugin)
            .insert_resource(AssetRoot::folder(assets()))
            .insert_resource(ItemKinds::read(assets().join("items.json")).expect("the items"))
            .insert_resource(PieceKinds::read(assets().join("pieces.json")).expect("the pieces"))
            .insert_resource(recipes().expect("the recipes"))
            .add_plugins((
                PhysicsPlugin::three_d(),
                BuildPlugin,
                StandardRenderPlugin::default(),
            ))
            .init_resource::<LookingAt>()
            .init_resource::<Menu>()
            .add_systems(Startup, begin)
            .init_resource::<Hand>()
            .add_message::<Thrown>()
            .add_systems(InputSchedule, carry.after(UiSystems))
            .add_systems(
                Frame,
                (
                    (look, choose, act, menu, make, hint).chain(),
                    (make_buttons, add_slots, show).chain(),
                )
                    .chain(),
            )
            .add_systems(
                FixedTick,
                (
                    look_at.before(BuildSystems::Aim),
                    pay.after(BuildSystems::Act),
                    throw,
                    pick_up,
                ),
            );
        app.set_clock(Clock::new(60.0, 8));
        app.world_mut()
            .resource_mut::<TypeRegistry>()
            .register_component::<Player>()
            .with_default::<Player>()
            .register_component::<Inventory>()
            .with_default::<Inventory>()
            .register_component::<Source>()
            .with_default::<Source>()
            .register_component::<Door>()
            .with_default::<Door>()
            .register_component::<Chest>()
            .with_default::<Chest>()
            .register_component::<Slots>()
            .with_default::<Slots>()
            .register_component::<MakeButton>()
            .with_default::<MakeButton>();
    }
}

pub fn assets() -> PathBuf {
    PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/assets"))
}

fn recipes() -> Result<Recipes, String> {
    let text = std::fs::read_to_string(assets().join("recipes.json")).map_err(|e| e.to_string())?;
    serde_json::from_str(&text).map_err(|e| e.to_string())
}

/// The game with its scene loaded.
pub fn app() -> Result<App, String> {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/scenes/outpost.scene.json");
    let text = std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?;
    let scene = Scene::from_text(&text).map_err(|e| format!("{path}: {e}"))?;
    let mut app = App::new();
    app.add_plugins(Outpost);
    quasar::scene::ecs::instantiate(app.world_mut(), &scene, &AssetFiles::folder(assets()))
        .map_err(|e| e.to_string())?;
    Ok(app)
}

fn begin(
    mut build: ResMut<BuildMode>,
    players: Query<Entity, With<Player>>,
    requests: Option<ResMut<WindowRequests>>,
) {
    build.reach = REACH;
    build.builder = players.iter().next();
    if let Some(mut requests) = requests {
        requests.cursor_capture = Some(true);
    }
}

/// `Frame`: turns with the mouse or the right stick, and walks.
fn look(
    input: Res<Input>,
    time: Res<FrameTime>,
    mut players: Query<(&mut Transform, &mut Character, &CharacterState), With<Player>>,
    mut eyes: Query<&mut Transform, (With<Camera>, Without<Player>)>,
) {
    let input = &input.0;
    let held = |k: Key| f32::from(input.held(k));
    let stick = |a: GamepadAxis| {
        let v = input.gamepad_axis(a);
        if v.abs() > 0.15 { v } else { 0.0 }
    };
    let (dx, dy) = input.relative_motion();
    let turn = 2.5 * time.delta.as_secs_f32();
    let right = dx as f32 * 0.0025 + stick(GamepadAxis::RightStickX) * turn;
    let down = dy as f32 * 0.0025 - stick(GamepadAxis::RightStickY) * turn;
    for mut eyes in &mut eyes {
        let (_, pitch, _) = eyes.rotation.to_euler(quasar::math::EulerRot::YXZ);
        eyes.rotation = Quat::from_rotation_x((pitch - down).clamp(-1.5, 1.5));
    }
    let x = held(Key::KeyD) - held(Key::KeyA) + stick(GamepadAxis::LeftStickX);
    let z = held(Key::KeyS) - held(Key::KeyW) - stick(GamepadAxis::LeftStickY);
    let jump = Button::Gamepad(GamepadButton::South);
    let jump = input.pressed(Key::Space) || input.button_pressed(jump);
    for (mut place, mut character, state) in &mut players {
        place.rotation = Quat::from_rotation_y(-right) * place.rotation;
        let way = Vec3::new(x, 0.0, z).clamp_length_max(1.0);
        character.walk = place.rotation * way * 5.0;
        if jump && state.on_ground {
            character.jump = 5.0;
        }
    }
}

/// `Frame`: what is in the hand decides what is built.
fn choose(
    input: Res<Input>,
    kinds: Res<PieceKinds>,
    mut build: ResMut<BuildMode>,
    mut players: Query<(&mut Player, &Inventory)>,
    mut bars: Query<(&Name, &mut Slots)>,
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
    for (mut player, items) in &mut players {
        let slot = keys.iter().position(|k| input.0.pressed(*k));
        let slot = slot.map_or(player.slot, |s| s as u32);
        let slot = (slot + next + (BAR - 1) * back) % BAR;
        if slot != player.slot {
            player.slot = slot;
        }
        let item = items.get(slot).map(|s| s.item.clone());
        build.piece = item.filter(|i| kinds.get(i).is_some());
        for (_, mut bar) in bars.iter_mut().filter(|(n, _)| n.as_str() == "hotbar") {
            if bar.selected != Some(slot) {
                bar.selected = Some(slot);
            }
        }
    }
}

/// `FixedTick`: finds what the player looks at.
#[allow(clippy::too_many_arguments)]
fn look_at(
    physics: Res<Physics>,
    cameras: Query<&GlobalTransform, With<Camera>>,
    players: Query<Entity, With<Player>>,
    parents: Query<&ChildOf>,
    pieces: Query<(), With<Piece>>,
    children: Query<&Children>,
    sources: Query<(), With<Source>>,
    doors: Query<(), With<Door>>,
    chests: Query<(), With<Chest>>,
    mut looking: ResMut<LookingAt>,
) {
    let hit = cameras.iter().next().and_then(|eyes| {
        let way = eyes.0.transform_vector3(Vec3::NEG_Z);
        let other = |e: Entity| !players.contains(e);
        physics.cast_ray_where(eyes.translation(), way, REACH, other)
    });
    let above =
        |e: Entity| std::iter::successors(Some(e), |e| parents.get(*e).ok().map(ChildOf::parent));
    let found = hit.and_then(|hit| {
        above(hit.collider).find_map(|e| {
            if sources.contains(e) {
                return Some(LookingAt::Source(e));
            }
            if doors.contains(e) {
                return Some(LookingAt::Door(e));
            }
            if !pieces.contains(e) {
                return None;
            }
            let mut parts = children.get(e).ok()?.iter();
            parts.find(|c| chests.contains(*c)).map(LookingAt::Chest)
        })
    });
    looking.set_if_neq(found.unwrap_or_default());
}

/// `Frame`: takes, builds, removes, turns and opens.
#[allow(clippy::too_many_arguments)]
fn act(
    input: Res<Input>,
    kinds: Res<ItemKinds>,
    looking: Res<LookingAt>,
    mut build: ResMut<BuildMode>,
    mut menu: ResMut<Menu>,
    mut actions: MessageWriter<BuildAction>,
    mut inventories: Query<&mut Inventory>,
    children: Query<&Children>,
    mut sources: Query<&mut Source>,
    mut doors: Query<(&mut Door, &mut Transform)>,
    mut commands: Commands,
) {
    let does = |key: Option<Key>, mouse: Option<MouseButton>, pad: GamepadButton| {
        key.is_some_and(|k| input.0.pressed(k))
            || mouse.is_some_and(|m| input.0.mouse_pressed(m))
            || input.0.button_pressed(Button::Gamepad(pad))
    };
    let Some(player) = build.builder else { return };
    if does(None, Some(MouseButton::Left), GamepadButton::RightTrigger) {
        if build.piece.is_some() {
            actions.write(BuildAction::Place);
        } else if let LookingAt::Source(entity) = *looking
            && let Ok(mut source) = sources.get_mut(entity)
            && let Ok(mut items) = inventories.get_mut(player)
        {
            let some = ItemStack::new(source.item.clone(), source.left.min(3));
            let count = some.count;
            let rest = items.add(some, &kinds).map_or(0, |s| s.count);
            source.left -= count - rest;
            if source.left == 0 {
                commands.entity(entity).despawn();
            }
        }
    }
    // Nothing in a chest is lost: it has to be empty.
    let mut full = |piece: Entity| {
        let parts = children.get(piece).ok();
        parts.is_some_and(|parts| {
            let mut parts = parts.iter();
            parts.any(|c| inventories.get_mut(c).is_ok_and(|i| !i.is_empty()))
        })
    };
    if does(None, Some(MouseButton::Right), GamepadButton::LeftTrigger)
        && let Some(piece) = build.target
        && !full(piece)
    {
        actions.write(BuildAction::Remove(piece));
    }
    if does(Some(Key::KeyZ), None, GamepadButton::DPadLeft)
        && let Some(undo) = build.undo.clone()
    {
        // A piece that comes back is paid for again.
        let has = |items: &Inventory| items.count(&undo.kind) > 0;
        let fine = match undo.entity {
            Some(piece) => !full(piece),
            None => inventories.get(player).is_ok_and(has),
        };
        if fine {
            actions.write(BuildAction::Undo);
        }
    }
    if does(Some(Key::KeyR), None, GamepadButton::DPadRight) {
        build.turn = (build.turn + 90.0) % 360.0;
    }
    if does(Some(Key::KeyE), None, GamepadButton::West) {
        match *looking {
            LookingAt::Door(entity) => {
                if let Ok((mut door, mut place)) = doors.get_mut(entity) {
                    door.open = !door.open;
                    let turn = if door.open { 100_f32 } else { 0.0 };
                    place.rotation = Quat::from_rotation_y(turn.to_radians());
                }
            }
            LookingAt::Chest(entity) => {
                *menu = Menu {
                    open: true,
                    chest: Some(entity),
                };
            }
            _ => {}
        }
    }
}

/// `Frame`: opens and closes the backpack.
fn menu(
    input: Res<Input>,
    mut menu: ResMut<Menu>,
    mut places: Query<(Entity, &Name, &mut UiPlace)>,
    mut slots: Query<(&Name, &mut Slots)>,
    mut screen: ResMut<UiScreen>,
    inventories: Query<(), With<Inventory>>,
) {
    // An open menu leaves only Escape and Start to the game.
    let leave = input.0.pressed(Key::Escape)
        || input
            .0
            .button_pressed(Button::Gamepad(GamepadButton::Start));
    let open = input.0.pressed(Key::Tab)
        || input
            .0
            .button_pressed(Button::Gamepad(GamepadButton::Select));
    if menu.open && (leave || menu.chest.is_some_and(|c| !inventories.contains(c))) {
        *menu = Menu::default();
    } else if !menu.open && open {
        menu.open = true;
    }
    if !menu.is_changed() {
        return;
    }
    for (entity, name, mut place) in &mut places {
        match name.as_str() {
            "menu" => place.hidden = !menu.open,
            "chest" => place.hidden = menu.chest.is_none(),
            "backpack" if menu.open => screen.focus(entity),
            _ => {}
        }
    }
    for (_, mut slots) in slots
        .iter_mut()
        .filter(|(n, _)| n.as_str() == "chest slots")
    {
        slots.entity = menu.chest;
    }
}

/// In the menu: a click makes this item.
#[derive(Component, Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct MakeButton {
    pub item: String,
}

/// `Frame`: puts the button and the picture of the item in each
/// [`MakeButton`].
fn make_buttons(
    new: Query<(Entity, &MakeButton), Added<MakeButton>>,
    recipes: Res<Recipes>,
    kinds: Res<ItemKinds>,
    mut commands: Commands,
) {
    for (entity, make) in &new {
        let makes = recipes.0.get(&make.item).map_or(1, |r| r.makes);
        let stack = ItemStack::new(make.item.clone(), makes);
        let button = UiButton {
            color: SLOT_COLOR,
            ..UiButton::new("", format!("make {}", make.item))
        };
        let (picture, count) = item_look(&stack, &kinds);
        let panel = UiPanel::invisible(UiLayout::Free);
        commands
            .entity(entity)
            .insert((panel, UiPlace::default().with_size(SLOT_SIZE, SLOT_SIZE)))
            .with_child((button, UiPlace::everywhere()))
            .with_child(picture)
            .with_child(count);
    }
}

/// `Frame`: makes what was clicked in the menu.
fn make(
    mut actions: MessageReader<UiAction>,
    recipes: Res<Recipes>,
    kinds: Res<ItemKinds>,
    mut players: Query<&mut Inventory, With<Player>>,
) {
    for action in actions.read() {
        let Some(item) = action.action.strip_prefix("make ") else {
            continue;
        };
        let Some(recipe) = recipes.0.get(item) else {
            continue;
        };
        for mut items in &mut players {
            // On a copy, which counts only if everything worked out.
            let mut after = items.clone();
            let paid = recipe.from.iter().all(|(i, n)| after.remove(i, *n));
            let made = ItemStack::new(item, recipe.makes);
            if paid && after.add(made, &kinds).is_none() {
                *items = after;
            }
        }
    }
}

/// `FixedTick`: a piece that is built leaves the inventory, and comes back
/// when it is removed.
fn pay(
    mut built: MessageReader<Built>,
    mut gone: MessageReader<Unbuilt>,
    kinds: Res<ItemKinds>,
    mut players: Query<(&Player, &mut Inventory, &GlobalTransform)>,
    mut commands: Commands,
) {
    for (player, mut items, place) in &mut players {
        for piece in built.read() {
            let hand = items.get(player.slot).is_some_and(|s| s.item == piece.kind);
            if hand {
                items.take(player.slot, 1);
            } else {
                items.remove(&piece.kind, 1);
            }
        }
        for piece in gone.read() {
            if let Some(rest) = items.add(ItemStack::new(piece.kind.clone(), 1), &kinds) {
                commands.spawn(loot(rest, place.translation()));
            }
        }
    }
}

fn loot(stack: ItemStack, at: Vec3) -> impl Bundle {
    let mut place = Transform::from_translation(at);
    place.scale = Vec3::splat(0.3);
    let mesh = Mesh {
        color: [0.75, 0.56, 0.35, 1.0],
        ..Mesh::default()
    };
    let loot = Loot { stack, rest: 90 };
    (loot, place, mesh, Collider::default(), Body::default())
}

/// `FixedTick`: what is dragged out of the menu lands in front of the player.
fn throw(
    mut thrown: MessageReader<Thrown>,
    players: Query<&GlobalTransform, With<Player>>,
    mut commands: Commands,
) {
    let Some(place) = players.iter().next() else {
        return;
    };
    let ahead = place.0.transform_vector3(Vec3::NEG_Z);
    for Thrown(stack) in thrown.read() {
        commands.spawn(loot(stack.clone(), place.translation() + ahead));
    }
}

/// `FixedTick`: takes up what lies near the player.
fn pick_up(
    kinds: Res<ItemKinds>,
    mut loot: Query<(Entity, &mut Loot, &GlobalTransform)>,
    mut players: Query<(&mut Inventory, &GlobalTransform), With<Player>>,
    mut commands: Commands,
) {
    for (entity, mut loot, place) in &mut loot {
        loot.rest = loot.rest.saturating_sub(1);
        for (mut items, player) in &mut players {
            let near = player.translation().distance(place.translation()) < 1.6;
            if loot.rest > 0 || !near {
                continue;
            }
            match items.add(loot.stack.clone(), &kinds) {
                Some(rest) => loot.stack = rest,
                None => {
                    commands.entity(entity).despawn();
                    break;
                }
            }
        }
    }
}

/// `Frame`: says what the player can do.
fn hint(
    looking: Res<LookingAt>,
    build: Res<BuildMode>,
    kinds: Res<ItemKinds>,
    sources: Query<&Source>,
    mut labels: Query<(&Name, &mut UiLabel)>,
) {
    let problem = build.ghost.as_ref().and_then(|g| g.problem.as_ref());
    let text = match (*looking).clone() {
        LookingAt::Door(_) => "E: open or close".into(),
        LookingAt::Chest(_) => "E: open".into(),
        LookingAt::Source(e) if build.piece.is_none() => {
            let item = sources.get(e).map_or("", |s| s.item.as_str());
            format!("Click: take {}", kinds.name(item).to_lowercase())
        }
        _ => problem.map(ToString::to_string).unwrap_or_default(),
    };
    for (_, mut label) in labels.iter_mut().filter(|(n, _)| n.as_str() == "hint") {
        if label.text != text {
            label.text.clone_from(&text);
        }
    }
}
