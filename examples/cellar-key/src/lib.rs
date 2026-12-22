//! A tiny game that is complete: a menu, a loading screen, a pause menu, two
//! scenes, a cellar that is a level of its own, games that are saved, and
//! friends who join over the network.
//!
//! Every screen and every place is a file in `scenes`. The code below has the
//! rules. None of its systems asks whether the game is paused or in a menu:
//! they run in one of the [`Screen`]s. And one line each says that the rules
//! are decided at one computer: `run_if(decides)`.
use quasar::components::ui::UiActionKind;
use quasar::ecs::__bevy as bevy_ecs;
use quasar::ecs::system::SystemParam;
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

/// Where a player wants to go. Every computer fills it in for its own player,
/// and the host gets it.
#[derive(Component, Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Steering {
    pub x: f32,
    pub z: f32,
}

/// The way out is found (a message, for everyone who plays).
#[derive(Message, Clone, Debug, Serialize, Deserialize)]
pub struct FoundTheWayOut;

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

/// Where others join, unless another game has it already.
pub const PORT: u16 = 7600;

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
            .add_plugins(MultiplayerPlugin::default())
            .add_player_input::<Steering>()
            .add_notice::<FoundTheWayOut>()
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
                (
                    steer,
                    walk,
                    (prowl, pick_up, change_level, leave_scene).run_if(decides),
                    win,
                )
                    .chain()
                    .run_if(in_state(Screen::Playing)),
            )
            .add_systems(TickEnd, arrive.run_if(decides))
            .add_systems(
                Frame,
                (
                    progress.run_if(in_state(Screen::Loading)),
                    keys.run_if(in_state(Screen::Playing)),
                    who_plays,
                    press,
                    follow_the_host,
                ),
            );
        app.set_clock(Clock::new(60.0, 8));
        app.world_mut()
            .resource_mut::<TypeRegistry>()
            .register_component::<Player>()
            .with_default::<Player>()
            .register_component::<Steering>()
            .with_default::<Steering>()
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

/// The one who sits here.
fn steer(
    input: Res<Input>,
    screen: Res<State<Screen>>,
    mut mine: Query<&mut Steering, With<Mine>>,
) {
    let held = |keys: [Key; 2]| f32::from(keys.iter().any(|k| input.0.held(*k)));
    let x = held([Key::KeyD, Key::ArrowRight]) - held([Key::KeyA, Key::ArrowLeft]);
    let z = held([Key::KeyS, Key::ArrowDown]) - held([Key::KeyW, Key::ArrowUp]);
    // With friends the game goes on behind the menu.
    let on = *screen.get() == Screen::Playing;
    for mut steering in &mut mine {
        let (x, z) = if on { (x, z) } else { (0.0, 0.0) };
        steering.set_if_neq(Steering { x, z });
    }
}

/// Everyone at the host, and one's own player without waiting for it.
fn walk(mut players: Query<(&mut Character, &Player, &Steering), Without<Replica>>) {
    for (mut character, player, to) in &mut players {
        let to = Vec3::new(to.x, 0.0, to.z).clamp_length_max(1.0);
        character.walk = to * player.speed;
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
    mut tell: Tell<FoundTheWayOut>,
) {
    for (exit, touching) in &exits {
        let may = |e: &Entity| players.get(*e).is_ok_and(|p| p.keys >= exit.keys);
        if !touching.iter().any(may) {
            continue;
        }
        if exit.scene.is_empty() {
            tell.everyone(FoundTheWayOut);
        } else {
            scenes.open(&exit.scene);
            screen.set(Screen::Loading);
        }
    }
}

fn win(
    mut found: MessageReader<FoundTheWayOut>,
    now: Res<State<Screen>>,
    mut screen: ResMut<NextState<Screen>>,
) {
    if found.read().count() > 0 && !now.is_in(Screen::Won) {
        screen.push(Screen::Won);
    }
}

/// The players have a `Keep`, so they go on to the next scene. There they
/// stand at the node `entrance`. In a game that was loaded it is where it was saved.
fn arrive(
    mut ready: MessageReader<SceneReady>,
    entrances: Query<&Transform, Without<Player>>,
    mut players: Query<&mut Transform, With<Player>>,
) {
    for scene in ready.read().filter(|s| !s.loaded) {
        let entrance = scene.node("entrance").and_then(|e| entrances.get(e).ok());
        if let Some(entrance) = entrance {
            for (i, mut player) in players.iter_mut().enumerate() {
                player.translation = entrance.translation + Vec3::Z * i as f32;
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

fn keys(players: Query<&Player, With<Mine>>, mut labels: Query<(&Name, &mut UiLabel)>) {
    let keys: u32 = players.iter().map(|p| p.keys).sum();
    for (_, mut label) in labels.iter_mut().filter(|(n, _)| n.as_str() == "keys") {
        label.set_if_neq(UiLabel {
            text: format!("Keys: {keys}"),
            ..label.clone()
        });
    }
}

/// Where friends can join, in the pause menu, and why it didn't work, in the
/// main menu.
fn who_plays(multiplayer: Res<Multiplayer>, mut labels: Query<(&Name, &mut UiLabel)>) {
    let text = match (multiplayer.address(), multiplayer.problem()) {
        (Some(at), _) => format!("Friends join at {at}"),
        (None, Some(problem)) => problem.to_owned(),
        _ => String::new(),
    };
    for (_, mut label) in labels.iter_mut().filter(|(n, _)| n.as_str() == "others") {
        if label.text != text {
            label.text.clone_from(&text);
        }
    }
}

/// Where the host goes, we go too: to the garden, or home.
fn follow_the_host(
    multiplayer: Res<Multiplayer>,
    mut ended: MessageReader<MultiplayerEnded>,
    now: Res<State<Screen>>,
    mut screen: ResMut<NextState<Screen>>,
    mut leave: Leave,
) {
    if ended.read().count() > 0 {
        leave.game();
        screen.set(Screen::Menu);
    } else if multiplayer.is_joining() && now.is_in(Screen::Playing) {
        screen.set(Screen::Loading);
    }
}

/// Back to the menu.
#[derive(SystemParam)]
struct Leave<'w, 's> {
    players: Query<'w, 's, Entity, With<Player>>,
    scenes: ResMut<'w, Scenes>,
    commands: Commands<'w, 's>,
}

impl Leave<'_, '_> {
    fn game(&mut self) {
        self.scenes.close_all();
        // They would stay, as they do between scenes.
        for player in &self.players {
            self.commands.entity(player).despawn();
        }
    }
}

/// What the buttons do, and Escape.
#[allow(clippy::too_many_arguments)]
fn press(
    mut actions: MessageReader<UiAction>,
    input: Res<Input>,
    now: Res<State<Screen>>,
    boxes: Query<&UiTextBox>,
    mut screen: ResMut<NextState<Screen>>,
    mut leave: Leave,
    mut saves: ResMut<Saves>,
    mut multiplayer: ResMut<Multiplayer>,
    mut exit: ResMut<AppExit>,
) {
    if input.0.pressed(Key::Escape) {
        match now.get() {
            Screen::Playing => screen.push(Screen::Paused),
            Screen::Paused => screen.pop(),
            _ => {}
        }
    }
    for action in actions.read() {
        if action.kind == UiActionKind::Changed {
            continue;
        }
        match action.action.as_str() {
            "new" => {
                saves.start(SLOT, "Cellar Key");
                leave.scenes.open("house");
                screen.set(Screen::Loading);
            }
            "load" if !saves.list().is_empty() => {
                saves.load(SLOT);
                screen.set(Screen::Loading);
            }
            "continue" => screen.pop(),
            "host" if multiplayer.is_alone() => {
                let hosted = multiplayer.host_on_port(PORT);
                if let Err(e) = hosted.or_else(|_| multiplayer.host_on_port(0)) {
                    eprintln!("cellar-key: {e}");
                }
            }
            "join" => {
                let address = boxes.iter().find(|b| b.action == "join");
                let address = address.map_or("", |b| b.text.trim());
                // Without a port it is the usual one.
                let address = match address.contains(':') {
                    true => address.to_owned(),
                    false => format!("{address}:{PORT}"),
                };
                match multiplayer.join(&address) {
                    Ok(()) => screen.set(Screen::Loading),
                    Err(e) => eprintln!("cellar-key: {e}"),
                }
            }
            "save" => saves.save(),
            "menu" => {
                saves.leave();
                multiplayer.leave();
                leave.game();
                screen.set(Screen::Menu);
            }
            "quit" => exit.request(0),
            _ => {}
        }
    }
}
