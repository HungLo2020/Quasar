//! The game: a scene file, the engine's plugins, and the few systems that
//! are this game's own.
//!
//! `scenes/main.scene.json` holds the block world, the player, the camera
//! and the light. The engine loads, lights, meshes and draws the blocks.
use crate::content::{self, Content};
use crate::creatures::{self, Gate, Herd, JustCame, Settled, Traveller};
use crate::menu::{self, Screen};
use crate::settings::Settings;
use crate::showcase::FLOW_INTERVAL;
use crate::terrain::{Shape, Terrain};
use crate::world::{self, EDGE, Player, Rules, Site, Steering, Water};
use crate::{BlocksError, Result, hud};
use quasar_assets::{AssetFiles, FileSource};
use quasar_components::{
    AssetRoot, BehaviourSystems, Camera, ComponentsPlugin, Elsewhere, InLevel, Light, Look, Mine,
    Origins, Projection, Resting, ShaderPack, Transform, ViewedLevel,
};
use quasar_ecs::query::Allow;
use quasar_input::{Key, MouseButton};
use quasar_jobs::{JobPool, JobPoolConfig};
use quasar_math::Vec3;
use quasar_reflect::TypeRegistry;
use quasar_render_graph::standard::{StandardRenderPlugin, VoxelDrawing};
use quasar_runtime::prelude::*;
use quasar_scene::Scene;
use quasar_systems::content::{Content as Files, ContentLoaded, ContentPlugin};
use quasar_systems::multiplayer::{
    Multiplayer, MultiplayerAppExt, MultiplayerPlugin, MultiplayerSettings, Replica, decides,
};
use quasar_systems::scenes::{SceneAppExt, Scenes, ScenesPlugin, open_now};
use quasar_systems::voxel::{
    VoxelOutline, VoxelPlugin, VoxelSystems, VoxelTerrains, VoxelWorld, Voxels, load_now,
};
use quasar_voxel_world::live::VoxelSetup;
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::{Arc, RwLock};

/// The game as a plugin, for the window, the editor, servers and tests.
#[derive(Clone)]
pub struct VoxelBlocks {
    pub settings: Settings,
    /// The blocks. Another one when their files change.
    pub content: Arc<RwLock<Arc<Content>>>,
    /// Whether anyone looks at it. A server doesn't draw.
    pub draws: bool,
    /// Whether the numbers and the hotbar are on the screen.
    pub hud: bool,
}

impl VoxelBlocks {
    /// The game that the command line asks for.
    pub fn new(settings: Settings) -> Result<Self> {
        let content = Arc::new(RwLock::new(Arc::new(settings.content()?)));
        Ok(Self {
            settings,
            content,
            draws: true,
            hud: true,
        })
    }

    /// Without a picture: servers, tests.
    pub fn unseen(mut self) -> Self {
        self.draws = false;
        self
    }

    pub fn without_hud(mut self) -> Self {
        self.hud = false;
        self
    }

    /// The game, with its world there unless it begins with the menu.
    pub fn app(self) -> Result<App> {
        let settings = self.settings.clone();
        let mut app = App::new();
        app.add_plugins(self);
        let world = app.world_mut();
        if let Some(file) = &settings.scene {
            let wrong = |e: String| BlocksError::invalid(format!("{}: {e}", file.display()));
            let text = std::fs::read_to_string(file).map_err(|e| wrong(e.to_string()))?;
            let scene = Scene::from_text(&text).map_err(|e| wrong(e.to_string()))?;
            world.resource_mut::<Scenes>().define(menu::WORLD, scene);
        }
        if let Some(address) = &settings.join {
            let joined = world.resource_mut::<Multiplayer>().join(address);
            joined.map_err(BlocksError::invalid)?;
            return Ok(app);
        }
        if settings.menu {
            return Ok(app);
        }
        if let Some(port) = settings.host {
            let mut multiplayer = world.resource_mut::<Multiplayer>();
            multiplayer.host_on_port(port).map_err(crate::err)?;
            if settings.headless {
                multiplayer.without_me();
            }
        }
        match &settings.world {
            Some(slot) => {
                if menu::play_now(world, slot).map_err(crate::err)? {
                    // Its land is as it was left.
                    show_as(world, &settings)?;
                    return Ok(app);
                }
            }
            None => {
                open_now(world, menu::WORLD).map_err(crate::err)?;
            }
        }
        apply(world, &settings)?;
        Ok(app)
    }

    /// What a [`VoxelWorld`] of this game is made of.
    fn make(&self, world: &VoxelWorld) -> (VoxelSetup, Rules) {
        let shape = match world.terrain.as_str() {
            "deep" => Shape::deep(),
            "mountains" => Shape::tall(),
            _ => Shape::classic(),
        };
        let content = self.content.read().expect("nobody fails with it").clone();
        world::setup(&content, shape, world.seed, self.settings.far_layered)
    }
}

impl Default for VoxelBlocks {
    fn default() -> Self {
        Self::new(Settings::default()).expect("the game's own blocks")
    }
}

/// The game's plugin, for the systems.
#[derive(Resource, Clone)]
pub(crate) struct Game(pub VoxelBlocks);

impl Game {
    /// The land of a block world.
    pub fn terrain(&self, world: &VoxelWorld) -> Terrain {
        self.0.make(world).1.terrain
    }
}

/// What the files say about the blocks now counts for new block worlds; the
/// engine starts the old ones again if it is something else than before.
fn take_content(_: On<ContentLoaded>, files: Res<Files>, game: Res<Game>) {
    let mut now = game.0.content.write().expect("nobody fails with it");
    match Content::from_engine(&files) {
        Ok(new) => *now = Arc::new(new.like(&now)),
        Err(e) => eprintln!("voxel-blocks: {e}"),
    }
}

/// Shows a world that was opened from the menu as the command line asks.
pub(crate) fn show_opened(world: &mut World) {
    let settings = world.resource::<Game>().0.settings.clone();
    if let Err(e) = show_as(world, &settings) {
        eprintln!("voxel-blocks: {e}");
    }
}

impl Plugin for VoxelBlocks {
    fn build(&self, app: &mut App) {
        let folder = Path::new(env!("CARGO_MANIFEST_DIR"));
        let files = AssetFiles::folder(&self.settings.assets);
        let mut packs = ContentPlugin::new().with_folder(content::BASE).watched();
        // The player's packs are anywhere on the disk.
        for (i, pack) in self.settings.packs.iter().enumerate() {
            let name = format!("packs/{i}");
            let source = FileSource::new(pack);
            match source.and_then(|source| files.add_folder(&name, Arc::new(source))) {
                Ok(()) => packs = packs.with_folder(name),
                Err(e) => eprintln!("voxel-blocks: {}: {e}", pack.display()),
            }
        }
        app.set_clock(Clock::new(60.0, 8))
            .add_plugins(ComponentsPlugin)
            .insert_resource(AssetRoot(files))
            .add_plugins((VoxelPlugin, ScenesPlugin::new(folder.join("scenes"))));
        app.add_plugins(packs).add_observer(take_content);
        creatures::add(app);
        app.add_plugins(MultiplayerPlugin {
            settings: MultiplayerSettings {
                // Of creatures, for example. Blocks see to it themselves.
                reach: Some(128.0),
                ..MultiplayerSettings::default()
            },
            ..MultiplayerPlugin::default()
        })
        .add_player_input::<Steering>()
        .share_resource::<Night>()
        .share_resource::<Day>();
        app.world_mut().resource_mut::<Multiplayer>().name = self.settings.name.clone();
        let first = if self.settings.join.is_some() {
            Screen::Loading
        } else if self.settings.menu {
            Screen::Menu
        } else {
            Screen::Playing
        };
        menu::add(app, first, self.settings.saves_folder());
        if self.draws {
            app.add_plugins(StandardRenderPlugin::default());
            VoxelDrawing::of(app.world_mut()).set_show_hidden(!self.settings.occlusion);
        } else if self.settings.menu || self.settings.join.is_some() {
            // Its buttons work without a picture too.
            app.add_plugins(quasar_systems::ui::UiPlugin);
        }
        if self.draws && self.hud {
            app.add_state_scene(Screen::Playing, "hud")
                .add_systems(Frame, hud::update.run_if(in_state(Screen::Playing)));
        }
        app.insert_resource(Game(self.clone()))
            .insert_resource(match (self.settings.travel, self.settings.autoplay) {
                (true, _) => Pilot::Travel,
                (_, true) => Pilot::Script,
                _ => Pilot::Keys,
            })
            .insert_resource(Night(self.settings.night))
            .init_resource::<NextInput>()
            .init_resource::<Played>()
            .init_resource::<Day>()
            .init_resource::<Settled>()
            .insert_resource(Herd(self.settings.creatures.unwrap_or(0)))
            .configure_sets(
                FixedTick,
                BehaviourSystems.run_if(in_state(Screen::Playing)),
            )
            .add_systems(
                FixedTick,
                (
                    (steer, play).chain().before(BehaviourSystems),
                    creatures::pass_gates
                        .after(BehaviourSystems)
                        .run_if(decides),
                )
                    .run_if(in_state(Screen::Playing)),
            )
            .add_systems(
                TickEnd,
                (
                    prepare,
                    (land, garden_and_water, creatures::settle)
                        .chain()
                        .run_if(decides),
                    find_home,
                )
                    .chain()
                    .after(VoxelSystems::Load),
            )
            .add_systems(
                PreFrame,
                (
                    creatures::place_gates,
                    daylight.run_if(in_state(Screen::Playing)),
                    see_far,
                ),
            );
        let mut terrains = app.world_mut().resource_mut::<VoxelTerrains>();
        let pool = match self.settings.workers {
            0 => None,
            n => JobPool::new(JobPoolConfig::new(n, 4096)).ok().map(Arc::new),
        };
        for name in ["classic", "mountains", "deep"] {
            let (game, pool) = (self.clone(), pool.clone());
            terrains.add(name, move |world, _| {
                let (mut setup, _) = game.make(world);
                setup.pool.clone_from(&pool);
                Ok(setup)
            });
        }
        app.world_mut()
            .resource_mut::<TypeRegistry>()
            .register_component::<Player>()
            .with_default::<Player>()
            .register_component::<Steering>()
            .with_default::<Steering>()
            .register_component::<Gate>()
            .with_default::<Gate>()
            .register_component::<Traveller>()
            .register_component::<JustCame>();
    }
}

/// Makes a new world of the land that the command line asks for, and leaves
/// the rest as it is.
fn apply(world: &mut World, settings: &Settings) -> Result<()> {
    let usual = Settings::default();
    let mut worlds = world.query_filtered::<&mut VoxelWorld, Allow<Resting>>();
    for mut blocks in worlds.iter_mut(world) {
        if settings.tall && blocks.terrain != "deep" {
            blocks.terrain = "mountains".into();
            blocks.height = settings.shape().top() as u32;
        }
        if settings.seed != usual.seed {
            blocks.seed = settings.seed;
        }
    }
    show_as(world, settings)
}

/// How much of a world is shown, and how, for new and for saved ones.
fn show_as(world: &mut World, settings: &Settings) -> Result<()> {
    let usual = Settings::default();
    let mut worlds = world.query_filtered::<&mut VoxelWorld, Allow<Resting>>();
    for mut blocks in worlds.iter_mut(world) {
        if settings.radius != usual.radius {
            // The ones at the edge are loaded, but not drawn.
            blocks.distance = settings.radius as u32 - 1;
        }
        if settings.far_levels != usual.far_levels {
            blocks.far = settings.far_levels;
        }
    }
    if settings.sculpted {
        // Morning mist settling at sea level, lamps glowing in it.
        let mut looks = world.query::<(&mut Look, &InLevel)>();
        let looks = looks.iter_mut(world);
        for (mut look, _) in looks.filter(|(_, l)| **l == InLevel::MAIN) {
            look.fog.ground = 0.06;
            look.fog.ground_height = 26.0;
            look.fog.ground_falloff = 0.3;
            look.fog.glow = 1.2;
        }
    }
    let packs = world.query::<&ShaderPack>().iter(world).count();
    if let Some(path) = settings.pipeline.as_ref().filter(|_| packs == 0) {
        let file = std::path::absolute(path).map_err(crate::err)?;
        if !file.is_file() {
            let missing = format!("pipeline: there is no file {}", path.display());
            return Err(BlocksError::invalid(missing));
        }
        // It can be anywhere on the disk.
        let source = FileSource::new(file.parent().unwrap_or(&file)).map_err(crate::err)?;
        let files = &world.resource::<AssetRoot>().0;
        let added = files.add_folder("pipeline", Arc::new(source));
        added.map_err(crate::err)?;
        let name = file.file_name().unwrap_or_default().to_string_lossy();
        world.spawn(ShaderPack::new(format!("pipeline/{name}")));
    }
    Ok(())
}

/// Loads everything around the player and waits for it.
pub fn load(app: &mut App) {
    app.startup();
    load_now(app.world_mut());
    app.world_mut().run_system_cached(prepare).expect("runs");
    app.world_mut().run_system_cached(land).expect("runs");
    app.world_mut().run_system_cached(find_home).expect("runs");
}

/// The entities of the game that runs (a resource), once its blocks are
/// there: the player of this computer, and the blocks of the level that it
/// is in. Where nobody plays there is none.
#[derive(Resource, Clone, Copy, Debug)]
pub struct Home {
    pub world: Entity,
    pub player: Entity,
}

/// The blocks and what this game knows about them.
///
/// # Panics
///
/// Before the world has started ([`Home`]).
pub fn home(world: &World) -> (&Voxels, &Rules) {
    let entity = world.entity(world.resource::<Home>().world);
    entity
        .get_components::<(&Voxels, &Rules)>()
        .expect("a running world")
}

/// The player and where it stands. Panics like [`home`].
pub fn player(world: &World) -> (Player, Vec3) {
    let entity = world.entity(world.resource::<Home>().player);
    let (player, at, level) = entity
        .get_components::<(&Player, &Transform, &InLevel)>()
        .expect("a player");
    let origins = world.resource::<Origins>();
    (*player, origins.to_world(*level, at.translation).as_vec3())
}

/// Who plays (a resource).
#[derive(Resource, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Pilot {
    /// Someone at the keyboard.
    #[default]
    Keys,
    /// [`world::autoplay_input`].
    Script,
    /// [`world::travel_input`].
    Travel,
}

/// What the player does in the next tick (a resource), if something else
/// than the [`Pilot`] decides: a network client, a test.
#[derive(Resource, Default)]
pub struct NextInput(pub Option<world::Input>);

/// The ticks played since the world started (a resource).
#[derive(Resource, Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Played(pub u64);

/// Whether it is night (a resource).
#[derive(Resource, Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Night(pub bool);

type Joined = (With<Mine>, Without<Player>);
type Ours = (With<Player>, Without<Elsewhere>);

/// Gives a world that has started the rules of this game, and our player at
/// someone else's what the host keeps to itself.
fn prepare(
    game: Res<Game>,
    worlds: Query<(Entity, &VoxelWorld), Added<Voxels>>,
    joined: Query<(Entity, &Transform), Joined>,
    mut commands: Commands,
) {
    for (world, settings) in &worlds {
        let (_, rules) = game.0.make(settings);
        commands.entity(world).insert((rules, Water::default()));
    }
    for (player, at) in &joined {
        let north = at.rotation * Vec3::NEG_Z;
        commands.entity(player).insert(Player {
            yaw: north.x.atan2(-north.z),
            landed: true,
            ..Player::default()
        });
    }
}

/// Puts a new player on the ground.
fn land(
    worlds: Query<(&Rules, &InLevel)>,
    mut players: Query<(&mut Player, &mut Transform, &InLevel)>,
    origins: Res<Origins>,
) {
    for (mut player, mut at, level) in players.iter_mut().filter(|(p, ..)| !p.landed) {
        let Some((rules, _)) = worlds.iter().find(|(_, l)| *l == level) else {
            continue;
        };
        let mut place = origins.to_world(*level, at.translation);
        let [x, _, z] = place.floor().as_ivec3().to_array();
        place.y = f64::from(rules.terrain.height(x, z) + 1);
        at.translation = origins.to_local(*level, place);
        player.landed = true;
    }
}

/// Follows our player from level to level.
fn find_home(
    players: Query<(Entity, &InLevel), Ours>,
    worlds: Query<(Entity, &InLevel), With<Rules>>,
    home: Option<Res<Home>>,
    mut commands: Commands,
) {
    let Some((player, level)) = players.iter().next() else {
        return;
    };
    // Until the blocks over there are made, it is where it was.
    if let Some((world, _)) = worlds.iter().find(|(_, l)| *l == level)
        && home.is_none_or(|h| h.world != world || h.player != player)
    {
        commands.insert_resource(Home { world, player });
    }
}

const DIGITS: [Key; 9] = [
    Key::Digit1,
    Key::Digit2,
    Key::Digit3,
    Key::Digit4,
    Key::Digit5,
    Key::Digit6,
    Key::Digit7,
    Key::Digit8,
    Key::Digit9,
];

/// What the keyboard and mouse ask for.
fn controls(input: &Input) -> world::Input {
    let i = &input.0;
    let axis = |more: Key, less: Key| f32::from(i.held(more)) - f32::from(i.held(less));
    let (dx, dy) = i.relative_motion();
    let scroll = i.scroll_lines().1;
    world::Input {
        forward: axis(Key::KeyW, Key::KeyS),
        strafe: axis(Key::KeyD, Key::KeyA),
        look: [dx as f32 * 0.0025, -dy as f32 * 0.0025],
        jump: i.held(Key::Space),
        descend: i.held(Key::ShiftLeft),
        remove: i.mouse_pressed(MouseButton::Left),
        place: i.mouse_pressed(MouseButton::Right),
        slot: DIGITS.iter().position(|k| i.pressed(*k)),
        cycle: i32::from(scroll < 0.0) - i32::from(scroll > 0.0),
        toggle_fly: i.pressed(Key::KeyF),
    }
}

/// What our player does.
#[allow(clippy::too_many_arguments)]
fn steer(
    input: Res<Input>,
    pilot: Res<Pilot>,
    screen: Res<State<Screen>>,
    mut next: ResMut<NextInput>,
    mut played: ResMut<Played>,
    mut mine: Query<(&Player, &Transform, &InLevel, &mut Steering), Without<Elsewhere>>,
    worlds: Query<(&Rules, &InLevel)>,
    origins: Res<Origins>,
) {
    let next = next.0.take();
    for (player, at, level, mut steering) in &mut mine {
        let Some((rules, _)) = worlds.iter().find(|(_, l)| *l == level) else {
            // The blocks over there are still being made.
            *steering = Steering::default();
            return;
        };
        // With others the world goes on behind the menu, without us.
        let on = *screen.get() == Screen::Playing;
        let does = match (next, *pilot) {
            _ if !on => world::Input::default(),
            (Some(input), _) => input,
            (_, Pilot::Keys) => controls(&input),
            (_, Pilot::Script) => world::autoplay_input(played.0),
            (_, Pilot::Travel) => {
                let place = origins.of(*level).as_ivec3().as_vec3() + at.translation;
                world::travel_input(rules, player, place)
            }
        };
        *steering = does.steer(player, rules.content.hotbar.len());
        steering.switch_night = on && input.0.pressed(Key::KeyN);
    }
    played.0 += 1;
}

type Blocks<'a> = (&'a mut Voxels, &'a Rules, &'a mut Water, &'a InLevel);
type Players<'a> = (
    Entity,
    &'a Steering,
    &'a mut Player,
    &'a mut Transform,
    &'a InLevel,
    Option<&'a Children>,
    Has<Elsewhere>,
);
type Eyes = (With<Camera>, Without<Player>);

/// One tick of the players: all of them at the host, and our own anywhere.
fn play(
    role: Res<Role>,
    mut night: ResMut<Night>,
    mut worlds: Query<Blocks>,
    mut players: Query<Players, Without<Replica>>,
    mut eyes: Query<&mut Transform, Eyes>,
    origins: Res<Origins>,
    mut commands: Commands,
) {
    for (entity, steering, mut player, mut at, level, children, elsewhere) in &mut players {
        if steering.switch_night && role.is_server() {
            night.0 = !night.0;
        }
        let Some((mut voxels, rules, mut water, _)) = worlds.iter_mut().find(|(.., l)| *l == level)
        else {
            continue;
        };
        let mut site = Site {
            voxels: &mut voxels,
            rules,
            water: &mut water,
            base: origins.of(*level).as_ivec3(),
        };
        site.play(&mut player, &mut at.translation, steering);
        if role.is_server() {
            site.work(&mut player, at.translation, steering);
        }
        let [turn, tilt] = player.turns();
        at.rotation = turn;
        for child in children.into_iter().flatten() {
            if let Ok(mut eyes) = eyes.get_mut(*child) {
                eyes.rotation = tilt;
            }
        }
        match player.target.filter(|_| !elsewhere) {
            Some(hit) => commands
                .entity(entity)
                .insert(VoxelOutline::around(hit.voxel.to_array())),
            None => commands.entity(entity).remove::<VoxelOutline>(),
        };
    }
}

/// Builds the showcase's garden when its ground is there, and lets water
/// flow.
fn garden_and_water(
    played: Res<Played>,
    mut worlds: Query<Blocks>,
    mut players: Query<(&mut Player, &mut Transform, &InLevel)>,
    origins: Res<Origins>,
) {
    for (mut voxels, rules, mut water, level) in &mut worlds {
        let mut site = Site {
            voxels: &mut voxels,
            rules,
            water: &mut water,
            base: origins.of(*level).as_ivec3(),
        };
        let mut here = players.iter_mut().filter(|(.., l)| *l == level);
        if let Some((mut player, mut at, _)) = here.next().filter(|_| *level == InLevel::MAIN) {
            site.grow_garden(&mut player, &mut at.translation);
        }
        if played.0.is_multiple_of(FLOW_INTERVAL) {
            site.flow();
        }
    }
}

/// Lets the fog begin and the view end where the blocks do.
fn see_far(
    worlds: Query<(Ref<VoxelWorld>, &InLevel)>,
    viewed: Res<ViewedLevel>,
    mut looks: Query<(&mut Look, &InLevel)>,
    mut cameras: Query<&mut Camera, Without<Elsewhere>>,
) {
    let level = viewed.level();
    let Some((blocks, _)) = worlds.iter().find(|(_, l)| **l == level) else {
        return;
    };
    if !blocks.is_changed() && !viewed.is_changed() {
        return;
    }
    let reach = blocks
        .reach()
        .max(((blocks.distance as i32 + 2) * EDGE) as f32);
    for (mut look, _) in looks.iter_mut().filter(|(_, l)| **l == level) {
        look.fog.start = reach * 0.55;
        look.fog.end = reach * 0.95;
    }
    for mut camera in &mut cameras {
        if let Projection::Perspective { far, .. } = &mut camera.projection {
            *far = reach + 64.0;
        }
    }
}

/// How bright and in which color it is.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Daylight {
    sky: [f32; 3],
    ambient: [f32; 3],
    sun: [f32; 3],
    intensity: f32,
    sky_brightness: f32,
    darkness: f32,
}

/// The day as the scene has it (a resource, saved with the game, which may
/// be saved at night).
#[derive(Resource, Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Day(Option<Daylight>);

/// A dark blue sky with a faint moon, so that lamps show.
const MOONLIGHT: Daylight = Daylight {
    sky: [0.11, 0.13, 0.2],
    ambient: [0.73; 3],
    sun: [0.55, 0.65, 1.0],
    intensity: 0.05,
    sky_brightness: 0.16,
    darkness: 0.12,
};

/// What it is as bright as in the Deep, where no sun is.
const GLOOM: [f32; 3] = [0.7; 3];

/// Changes the scene when [`Night`] does, or when the player is in the other
/// level. The day is as the scene has it.
#[allow(clippy::too_many_arguments)]
fn daylight(
    night: Res<Night>,
    viewed: Res<ViewedLevel>,
    mut day: ResMut<Day>,
    mut was: Local<Option<(Entity, bool, InLevel)>>,
    mut cameras: Query<&mut Camera, Without<Elsewhere>>,
    role: Res<Role>,
    mut lights: Query<(&mut Light, &InLevel)>,
    mut looks: Query<(&mut Look, &InLevel)>,
    mut worlds: Query<(Entity, &mut VoxelWorld, &InLevel), Allow<Resting>>,
) {
    let main = |level: &InLevel| *level == InLevel::MAIN;
    let (Ok(mut camera), Some((world, mut blocks, _))) = (
        cameras.single_mut(),
        worlds.iter_mut().find(|(.., l)| main(l)),
    ) else {
        return;
    };
    let (Some((mut sun, _)), Some(mut look)) = (
        lights.iter_mut().find(|(_, l)| main(l)),
        looks
            .iter_mut()
            .find(|(_, l)| main(l))
            .map(|(look, _)| look),
    ) else {
        return;
    };
    let level = viewed.level();
    let is = (world, night.0, level);
    if *was == Some(is) {
        return;
    }
    let is_day = match was.replace(is) {
        Some((before, night, level)) if before == world => !night && main(&level),
        // A new world, or a loaded one that knows.
        _ => day.0.is_none(),
    };
    let [r, g, b, _] = camera.clear_color;
    let seen = Daylight {
        sky: [r, g, b],
        ambient: camera.ambient,
        sun: sun.color,
        intensity: sun.intensity,
        sky_brightness: blocks.sky_brightness,
        darkness: blocks.darkness,
    };
    // Who joined gets it from the host.
    if is_day && role.is_server() {
        day.0 = Some(seen);
    }
    let now = match day.0 {
        Some(day) if !night.0 => day,
        _ => MOONLIGHT,
    };
    if now != seen {
        look.fog.color = now.sky;
        sun.color = now.sun;
        sun.intensity = now.intensity;
        blocks.sky_brightness = now.sky_brightness;
        blocks.darkness = now.darkness;
    }
    let ([r, g, b], ambient) = match looks.iter().find(|(_, l)| **l == level) {
        Some((look, _)) if !main(&level) => (look.fog.color, GLOOM),
        _ => (now.sky, now.ambient),
    };
    camera.clear_color = [r, g, b, 1.0];
    camera.ambient = ambient;
}

/// Hash of the edited world, its light and the player. Panics like
/// [`home`].
pub fn state_hash(world: &World) -> u64 {
    let (voxels, rules) = home(world);
    let (player, at) = player(world);
    rules.state_hash(voxels, at, &player)
}
