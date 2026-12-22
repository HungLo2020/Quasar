//! The main menu, the loading screen and the pause menu, and the worlds
//! that are saved.
//!
//! The screens are `scenes/menu.scene.json`, `loading.scene.json` and
//! `paused.scene.json`. A game is always in one of the [`Screen`]s, and the
//! systems that play it run only in [`Screen::Playing`]: none of them asks
//! what else is going on.
use crate::creatures::Settled;
use crate::game::{Day, Game, Home, Night, Played};
use quasar_components::Resting;
use quasar_components::ui::{
    UiAction, UiActionKind, UiAlign, UiBar, UiButton, UiLabel, UiLayout, UiPanel, UiPicture,
    UiPlace, UiTextBox, UiToggle,
};
use quasar_components::voxel::VoxelWorld;
use quasar_ecs::query::Allow;
use quasar_input::Key;
use quasar_runtime::prelude::*;
use quasar_systems::multiplayer::{Multiplayer, MultiplayerEnded};
use quasar_systems::saves::{
    GameLoaded, SaveFailed, Saved, Saves, SavesPlugin, load_now, save_now,
};
use quasar_systems::scenes::{LoadingState, SceneAppExt, SceneSystems, Scenes, open_now};
use std::time::Duration;

/// What the game is doing.
#[derive(States, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Screen {
    Menu,
    Loading,
    Playing,
    /// On top of [`Screen::Playing`]: the world stands still.
    Paused,
    /// On top of [`Screen::Paused`], while the world is saved for the last
    /// time.
    Leaving,
}

/// Where others join, unless another game has it already.
pub const PORT: u16 = 7600;

/// The scene that is a world.
pub const WORLD: &str = "main";

/// What a new world is to be like (a resource), until it is there.
#[derive(Resource, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NewWorld {
    pub seed: u64,
    pub mountains: bool,
}

pub(crate) fn add(app: &mut App, first: Screen, saves: std::path::PathBuf) {
    app.init_state(first)
        .pause_in(Screen::Paused)
        .add_state_scene(Screen::Menu, "menu")
        .add_state_scene(Screen::Loading, "loading")
        .add_state_scene(Screen::Paused, "paused")
        .add_state_scene(Screen::Leaving, "leaving")
        .add_plugins((
            SavesPlugin::new(saves)
                .with_resource::<Settled>()
                .with_resource::<Night>()
                .with_resource::<Day>()
                .with_resource::<Played>(),
            LoadingState::new(Screen::Loading, Screen::Playing, Screen::Menu)
                .at_least(Duration::from_millis(300)),
        ))
        .add_message::<UiAction>()
        .add_systems(OnEnter(Screen::Menu), list_worlds)
        .add_systems(TickEnd, shape.after(SceneSystems))
        .add_systems(
            Frame,
            (
                choose_world.run_if(in_state(Screen::Menu)),
                show_progress.run_if(in_state(Screen::Loading)),
                choose_in_pause.run_if(on_top(Screen::Paused)),
                leave.run_if(in_state(Screen::Leaving)),
                pause,
                who_plays,
                follow_the_host,
                say_problems,
            ),
        )
        .add_systems(Shutdown, save_before_leaving);
    app.world_mut().resource_mut::<Saves>().autosave = Some(Duration::from_secs(300));
}

/// Starts a new world that is saved in a slot of its own.
pub fn start(scenes: &mut Scenes, saves: &mut Saves, name: &str) {
    let name = match name.trim() {
        "" => "New world",
        name => name,
    };
    let slot = saves.slots().free(name);
    saves.start(&slot, name);
    scenes.open(WORLD);
}

/// Gives a new world its seed and land, and shows any as was asked. Its blocks are made from the next
/// tick on.
fn shape(
    new: Option<Res<NewWorld>>,
    mut worlds: Query<&mut VoxelWorld, (Added<VoxelWorld>, Allow<Resting>)>,
    mut commands: Commands,
) {
    if worlds.is_empty() {
        return;
    }
    commands.queue(crate::game::show_opened);
    let Some(new) = new else { return };
    for mut world in &mut worlds {
        world.seed = new.seed;
        if new.mountains && world.terrain == "classic" {
            world.terrain = "mountains".into();
            world.height = crate::terrain::Shape::tall().top() as u32;
        }
        commands.remove_resource::<NewWorld>();
    }
}

/// How long something was played.
fn time(seconds: f64) -> String {
    let minutes = (seconds / 60.0) as u64;
    match (minutes / 60, minutes % 60) {
        (0, m) => format!("{m} min"),
        (h, m) => format!("{h} h {m} min"),
    }
}

/// Days since 1970 as year, month and day.
fn date(seconds: u64) -> String {
    let days = (seconds / 86_400) as i64 + 719_468;
    let era = days / 146_097;
    let day_of_era = days % 146_097;
    let year = (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year + year / 4 - year / 100);
    let month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month + 2) / 5 + 1;
    let month = if month < 10 { month + 3 } else { month - 9 };
    let year = year + era * 400 + i64::from(month <= 2);
    format!("{year}-{month:02}-{day:02}")
}

fn row(list: &mut ChildSpawnerCommands, saved: &Saved) {
    let panel = UiPanel {
        layout: UiLayout::Row,
        align: UiAlign::Center,
        padding: 8.0,
        ..UiPanel::default()
    };
    list.spawn(panel).with_children(|row| {
        let place = UiPlace::default().with_size(128.0, 72.0);
        match saved.picture() {
            Some(file) => row.spawn((UiPicture::new(file.to_string_lossy()), place)),
            None => row.spawn((UiPanel::default(), place)),
        };
        let info = &saved.info;
        let text = format!(
            "{}\n{}, played {}",
            info.name,
            date(info.saved_at),
            time(info.played)
        );
        let place = UiPlace::default().with_size(260.0, 0.0);
        row.spawn((UiLabel::new(text).with_size(16.0), place));
        for (label, action) in [("Play", "play"), ("Copy", "copy"), ("Delete", "delete")] {
            let button = UiButton::new(label, format!("{action} {}", saved.slot));
            row.spawn(button.with_size(16.0));
        }
    });
}

fn list_worlds(saves: Res<Saves>, lists: Query<(Entity, &Name)>, mut commands: Commands) {
    let Some((list, _)) = lists.iter().find(|(_, n)| n.as_str() == "worlds") else {
        return;
    };
    commands.entity(list).despawn_children();
    commands.entity(list).with_children(|list| {
        let worlds = saves.list();
        if worlds.is_empty() {
            list.spawn(UiLabel::new("No worlds yet").with_size(16.0));
        }
        for saved in &worlds {
            row(list, saved);
        }
    });
}

#[allow(clippy::too_many_arguments)]
fn choose_world(
    mut actions: MessageReader<UiAction>,
    boxes: Query<(&Name, &UiTextBox)>,
    toggles: Query<&UiToggle>,
    mut buttons: Query<&mut UiButton>,
    game: Res<Game>,
    mut saves: ResMut<Saves>,
    mut scenes: ResMut<Scenes>,
    mut screen: ResMut<NextState<Screen>>,
    mut multiplayer: ResMut<Multiplayer>,
    mut exit: ResMut<AppExit>,
    mut commands: Commands,
) {
    for action in actions.read() {
        if action.kind == UiActionKind::Changed {
            continue;
        }
        let (what, slot) = action
            .action
            .split_once(' ')
            .unwrap_or((&action.action, ""));
        let done = match what {
            "create" => {
                let text = |name: &str| {
                    let found = boxes.iter().find(|(n, _)| n.as_str() == name);
                    found.map_or(String::new(), |(_, b)| b.text.trim().to_owned())
                };
                let seed = text("seed");
                // Words are as good a seed as numbers.
                let settings = &game.0.settings;
                let words = || quasar_core::noise::hash_u64(number_of(&seed));
                commands.insert_resource(NewWorld {
                    seed: seed.parse().unwrap_or_else(|_| words()),
                    mountains: settings.tall || toggles.iter().any(|t| t.on),
                });
                commands.insert_resource(Settled::default());
                commands.insert_resource(Night(settings.night));
                commands.insert_resource(Day::default());
                commands.insert_resource(Played::default());
                start(&mut scenes, &mut saves, &text("name"));
                screen.set(Screen::Loading);
                Ok(())
            }
            "join" => {
                let address = boxes.iter().find(|(n, _)| n.as_str() == "address");
                let address = address.map_or("", |(_, b)| b.text.trim());
                // Without a port it is the usual one.
                let address = match address.contains(':') {
                    true => address.to_owned(),
                    false => format!("{address}:{PORT}"),
                };
                // If it fails, the menu says why.
                if multiplayer.join(&address).is_ok() {
                    screen.set(Screen::Loading);
                }
                continue;
            }
            "play" => {
                saves.load(slot);
                screen.set(Screen::Loading);
                Ok(())
            }
            "copy" => {
                let from = saves.list().into_iter().find(|s| s.slot == slot);
                let name = from.map_or(slot.to_owned(), |s| format!("{} (copy)", s.info.name));
                let to = saves.slots().free(&name);
                saves.slots().copy(slot, &to, &name)
            }
            "delete" => {
                // Not with a single click.
                if let Ok(mut button) = buttons.get_mut(action.entity) {
                    button.text = "Really?".into();
                    button.color = [0.75, 0.2, 0.15, 1.0];
                    button.action = format!("really {slot}");
                }
                continue;
            }
            "really" => saves.slots().delete(slot),
            "quit" => {
                exit.request(0);
                continue;
            }
            _ => continue,
        };
        if let Err(e) = done {
            eprintln!("voxel-blocks: {slot}: {e}");
        }
        commands.run_system_cached(list_worlds);
    }
}

/// A number for some words; for none, a different one every time.
fn number_of(words: &str) -> u64 {
    if words.is_empty() {
        let now = std::time::SystemTime::now();
        let now = now.duration_since(std::time::UNIX_EPOCH);
        return now.map_or(1, |t| t.as_nanos() as u64);
    }
    let add = |h: u64, b: u8| (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3);
    words.bytes().fold(0xcbf2_9ce4_8422_2325, add)
}

fn show_progress(scenes: Res<Scenes>, mut bars: Query<&mut UiBar>) {
    for mut bar in &mut bars {
        bar.value = scenes.progress() * bar.max;
    }
}

/// Escape stops the game and goes on with it.
fn pause(input: Res<Input>, now: Res<State<Screen>>, mut next: ResMut<NextState<Screen>>) {
    if input.0.pressed(Key::Escape) {
        match now.get() {
            Screen::Playing => next.push(Screen::Paused),
            Screen::Paused => next.pop(),
            _ => {}
        }
    }
}

fn choose_in_pause(
    mut actions: MessageReader<UiAction>,
    mut saves: ResMut<Saves>,
    mut multiplayer: ResMut<Multiplayer>,
    mut screen: ResMut<NextState<Screen>>,
) {
    for action in actions.read() {
        match action.action.as_str() {
            "continue" => screen.pop(),
            // Of a game that was joined the host has the world.
            "save" if !multiplayer.is_joined() => saves.save(),
            "host" if multiplayer.is_alone() => {
                let hosted = multiplayer.host_on_port(PORT);
                if let Err(e) = hosted.or_else(|_| multiplayer.host_on_port(0)) {
                    eprintln!("voxel-blocks: {e}");
                }
            }
            "leave" => {
                if saves.slot().is_some() && !multiplayer.is_joined() {
                    saves.save();
                }
                screen.push(Screen::Leaving);
            }
            _ => {}
        }
    }
}

/// Goes to the menu when the world is on the disk.
fn leave(
    mut saves: ResMut<Saves>,
    mut scenes: ResMut<Scenes>,
    mut multiplayer: ResMut<Multiplayer>,
    mut screen: ResMut<NextState<Screen>>,
    mut commands: Commands,
) {
    if saves.is_saving() {
        return;
    }
    if saves.slot().is_some() && saves.problem().is_some() {
        // Nothing is lost: the player can try again.
        screen.pop();
        return;
    }
    multiplayer.leave();
    saves.leave();
    scenes.close_all();
    commands.remove_resource::<Home>();
    screen.set(Screen::Menu);
}

/// Where others can join, in the pause menu, and why we couldn't, in the
/// main menu.
fn who_plays(multiplayer: Res<Multiplayer>, mut labels: Query<(&Name, &mut UiLabel)>) {
    let text = match (multiplayer.address(), multiplayer.problem()) {
        (Some(at), _) => {
            let names: Vec<&str> = multiplayer.players().values().map(String::as_str).collect();
            format!("Friends join at {at}\n{}", names.join(", "))
        }
        _ if multiplayer.is_joined() => "The host saves this world".into(),
        (None, Some(problem)) => problem.to_owned(),
        _ => String::new(),
    };
    for (_, mut label) in labels.iter_mut().filter(|(n, _)| n.as_str() == "others") {
        if label.text != text {
            label.text.clone_from(&text);
        }
    }
}

/// Where the host goes, we go too, or home.
fn follow_the_host(
    multiplayer: Res<Multiplayer>,
    mut ended: MessageReader<MultiplayerEnded>,
    now: Res<State<Screen>>,
    mut scenes: ResMut<Scenes>,
    mut screen: ResMut<NextState<Screen>>,
    mut commands: Commands,
) {
    if ended.read().count() > 0 {
        scenes.close_all();
        commands.remove_resource::<Home>();
        screen.set(Screen::Menu);
    } else if multiplayer.is_joining() && now.is_in(Screen::Playing) {
        screen.set(Screen::Loading);
    }
}

fn say_problems(mut failed: MessageReader<SaveFailed>, mut loaded: MessageReader<GameLoaded>) {
    for f in failed.read() {
        eprintln!("voxel-blocks: {f:?}");
    }
    for problem in loaded.read().flat_map(|l| &l.problems) {
        eprintln!("voxel-blocks: {problem}");
    }
}

/// A world that is played is saved when the window is closed.
fn save_before_leaving(world: &mut World) {
    if world.resource::<Saves>().slot().is_some()
        && let Err(e) = save_now(world)
    {
        eprintln!("voxel-blocks: {e}");
    }
}

/// Plays the saved world of the slot `slot`, which is made if there is
/// none, without the menu. For scripts and tests: it is there on return.
/// Returns whether there was one.
pub fn play_now(world: &mut World, slot: &str) -> Result<bool, String> {
    let there = world.resource::<Saves>().slots().newest(slot);
    if there.map_err(|e| e.to_string())?.is_some() {
        return load_now(world, slot).map(|()| true);
    }
    world.resource_mut::<Saves>().start(slot, slot);
    open_now(world, WORLD).map(|_| false)
}
