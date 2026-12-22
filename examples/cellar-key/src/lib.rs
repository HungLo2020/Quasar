//! A tiny game that is complete: a menu, a loading screen, a pause menu, two
//! scenes, a cellar that is a level of its own, and games that are saved.
//!
//! Every screen and every place is a file in `scenes`. The code below has the
//! rules. None of its systems asks whether the game is paused or in a menu:
//! they run in one of the [`Screen`]s.
use quasar::math::Vec3;
use quasar::prelude::*;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// What the game is doing.
#[derive(States, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Screen {
    Menu,
    Loading,
    Playing,
    /// On top of `Playing`.
    Paused,
    /// Also on top of it: the way out is found.
    Won,
}

/// Who plays.
#[derive(Component, Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Player {
    pub speed: f32,
    /// Keys in the pocket.
    pub keys: u32,
}

/// Lies around until the player comes by.
#[derive(Component, Clone, Debug, Default, Serialize, Deserialize)]
pub struct KeyItem {}

/// Leads to the doorway of another level that leads back.
#[derive(Component, Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Doorway {
    /// The level's name; empty for the main one.
    pub to: String,
    /// Where someone comes out, from its middle.
    pub out: Vec3,
}

/// Takes the player to another scene, or out of the game if it names none.
#[derive(Component, Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Exit {
    pub scene: String,
    pub keys: u32,
}

/// Goes from one side of every doorway to the other, all day long.
#[derive(Component, Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Cat {
    pub speed: f32,
    /// It has had a look around here, and goes back.
    pub bored: bool,
}

/// The slot that games are saved in. This game has only one.
pub const SLOT: &str = "game";

/// The game. It begins with the menu.
#[derive(Clone)]
pub struct CellarKey {
    pub saves: PathBuf,
}

impl Plugin for CellarKey {
    fn build(&self, app: &mut App) {
        let scenes = Path::new(env!("CARGO_MANIFEST_DIR")).join("scenes");
        app.add_plugins((ComponentsPlugin::default(), ScenesPlugin::new(scenes)))
            .add_plugins((PhysicsPlugin::three_d(), StandardRenderPlugin::default()))
            .add_plugins(SavesPlugin::new(&self.saves).keeping(3))
            // One line for each screen.
            .init_state(Screen::Menu)
            .pause_in(Screen::Paused)
            .pause_in(Screen::Won)
            .add_state_scene(Screen::Menu, "menu")
            .add_state_scene(Screen::Loading, "loading")
            .add_state_scene(Screen::Playing, "hud")
            .add_state_scene(Screen::Paused, "paused")
            .add_state_scene(Screen::Won, "won")
            .add_plugins(
                LoadingState::new(Screen::Loading, Screen::Playing, Screen::Menu)
                    .at_least(Duration::from_millis(500)),
            )
            .add_systems(
                FixedTick,
                (walk, prowl, pick_up, change_level, leave_scene)
                    .chain()
                    .run_if(in_state(Screen::Playing)),
            )
            .add_systems(TickEnd, arrive)
            .add_systems(
                Frame,
                (
                    progress.run_if(in_state(Screen::Loading)),
                    keys.run_if(in_state(Screen::Playing)),
                    press,
                ),
            );
        app.set_clock(Clock::new(60.0, 8));
        app.world_mut()
            .resource_mut::<TypeRegistry>()
            .register_component::<Player>()
            .with_default::<Player>()
            .register_component::<KeyItem>()
            .with_default::<KeyItem>()
            .register_component::<Doorway>()
            .with_default::<Doorway>()
            .register_component::<Exit>()
            .with_default::<Exit>()
            .register_component::<Cat>()
            .with_default::<Cat>();
        app.world_mut().resource_mut::<Saves>().autosave = Some(Duration::from_secs(60));
    }
}

// ── The rules ──────────────────────────────────────────────────────────

fn walk(input: Res<Input>, mut players: Query<(&mut Character, &Player)>) {
    let held = |keys: [Key; 2]| f32::from(keys.iter().any(|k| input.0.held(*k)));
    let x = held([Key::KeyD, Key::ArrowRight]) - held([Key::KeyA, Key::ArrowLeft]);
    let z = held([Key::KeyS, Key::ArrowDown]) - held([Key::KeyW, Key::ArrowUp]);
    for (mut character, player) in &mut players {
        character.walk = Vec3::new(x, 0.0, z).normalize_or_zero() * player.speed;
    }
}

/// Also runs where the player isn't: the cat walks on in the other level.
fn prowl(
    mut cats: Query<(&mut Cat, &mut Character, &Transform, &InLevel)>,
    doorways: Query<(&Transform, &Doorway, &InLevel)>,
) {
    for (mut cat, mut character, at, level) in &mut cats {
        let Some((door, way, _)) = doorways.iter().find(|(.., l)| *l == level) else {
            continue;
        };
        let goal = if cat.bored {
            door.translation
        } else {
            door.translation + way.out * 3.0
        };
        let left = (goal - at.translation).with_y(0.0);
        cat.bored |= left.length() < 0.2;
        character.walk = left.normalize_or_zero() * cat.speed;
    }
}

fn pick_up(
    keys: Query<(Entity, &Touching), With<KeyItem>>,
    mut players: Query<&mut Player>,
    mut commands: Commands,
) {
    for (key, touching) in &keys {
        if let Some(entity) = touching.iter().find(|e| players.contains(**e)) {
            players.get_mut(*entity).expect("just found").keys += 1;
            commands.entity(key).despawn();
        }
    }
}

fn change_level(
    doorways: Query<(&Doorway, &InLevel, &Transform, &Touching)>,
    mut walkers: Query<(&Transform, Option<&mut Cat>), With<Character>>,
    levels: Levels,
    mut commands: Commands,
) {
    for (doorway, here, _, touching) in &doorways {
        let other = doorways.iter().find(|(other, there, ..)| {
            levels.name(**there) == doorway.to && other.to == levels.name(*here)
        });
        let Some((other, there, frame, _)) = other else {
            continue;
        };
        for entity in touching.iter() {
            let Ok((at, cat)) = walkers.get_mut(*entity) else {
                continue;
            };
            let mut to = *at;
            to.translation = (frame.translation + other.out).with_y(at.translation.y);
            commands.entity(*entity).move_to_level(*there, to);
            if let Some(mut cat) = cat {
                cat.bored = false;
            }
        }
    }
}

fn leave_scene(
    exits: Query<(&Exit, &Touching)>,
    players: Query<&Player>,
    mut scenes: ResMut<Scenes>,
    mut screen: ResMut<NextState<Screen>>,
) {
    for (exit, touching) in &exits {
        let may = |e: &Entity| players.get(*e).is_ok_and(|p| p.keys >= exit.keys);
        if !touching.iter().any(may) {
            continue;
        }
        if exit.scene.is_empty() {
            screen.push(Screen::Won);
        } else {
            scenes.open(&exit.scene);
            screen.set(Screen::Loading);
        }
    }
}

/// The player has a `Keep`, so it goes on to the next scene. There it stands
/// at the node `entrance`. In a game that was loaded it is where it was saved.
fn arrive(
    mut ready: MessageReader<SceneReady>,
    entrances: Query<&Transform, Without<Player>>,
    mut players: Query<&mut Transform, With<Player>>,
) {
    for scene in ready.read().filter(|s| !s.loaded) {
        let entrance = scene.node("entrance").and_then(|e| entrances.get(e).ok());
        if let Some(entrance) = entrance {
            for mut player in &mut players {
                player.translation = entrance.translation;
            }
        }
    }
}

// ── The screens ────────────────────────────────────────────────────────

fn progress(scenes: Res<Scenes>, mut bars: Query<&mut UiBar>) {
    for mut bar in &mut bars {
        bar.value = scenes.progress() * bar.max;
    }
}

fn keys(players: Query<&Player>, mut labels: Query<(&Name, &mut UiLabel)>) {
    let keys: u32 = players.iter().map(|p| p.keys).sum();
    for (_, mut label) in labels.iter_mut().filter(|(n, _)| n.as_str() == "keys") {
        label.set_if_neq(UiLabel {
            text: format!("Keys: {keys}"),
            ..label.clone()
        });
    }
}

/// What the buttons do, and Escape.
#[allow(clippy::too_many_arguments)]
fn press(
    mut actions: MessageReader<UiAction>,
    input: Res<Input>,
    now: Res<State<Screen>>,
    players: Query<Entity, With<Player>>,
    mut screen: ResMut<NextState<Screen>>,
    mut scenes: ResMut<Scenes>,
    mut saves: ResMut<Saves>,
    mut exit: ResMut<AppExit>,
    mut commands: Commands,
) {
    if input.0.pressed(Key::Escape) {
        match now.get() {
            Screen::Playing => screen.push(Screen::Paused),
            Screen::Paused => screen.pop(),
            _ => {}
        }
    }
    for action in actions.read() {
        match action.action.as_str() {
            "new" => {
                saves.start(SLOT, "Cellar Key");
                scenes.open("house");
                screen.set(Screen::Loading);
            }
            "load" if !saves.list().is_empty() => {
                saves.load(SLOT);
                screen.set(Screen::Loading);
            }
            "continue" => screen.pop(),
            "save" => saves.save(),
            "menu" => {
                saves.leave();
                scenes.close_all();
                // It would stay, as it does between scenes.
                players.iter().for_each(|p| commands.entity(p).despawn());
                screen.set(Screen::Menu);
            }
            "quit" => exit.request(0),
            _ => {}
        }
    }
}
