//! The game: a scene file, the engine's plugins, and the few systems that
//! are this game's own.
//!
//! `scenes/main.scene.json` holds the block world, the player, the camera
//! and the light. The engine loads, lights, meshes and draws the blocks.
use crate::content::Content;
use crate::settings::Settings;
use crate::showcase::FLOW_INTERVAL;
use crate::terrain::Shape;
use crate::world::{self, EDGE, Player, Rules, Site, Water};
use crate::{BlocksError, Result, hud};
use quasar_components::{
    AssetRoot, Camera, ComponentsPlugin, Light, Look, Projection, ShaderPack, Transform,
};
use quasar_input::{Key, MouseButton};
use quasar_jobs::{JobPool, JobPoolConfig};
use quasar_math::Vec3;
use quasar_reflect::TypeRegistry;
use quasar_render_graph::standard::{StandardRenderPlugin, VoxelDrawing};
use quasar_runtime::prelude::*;
use quasar_scene::{DirAssets, Scene};
use quasar_systems::voxel::{
    VoxelOutline, VoxelPlugin, VoxelSystems, VoxelTerrains, VoxelWorld, Voxels, load_now,
};
use quasar_voxel_world::live::VoxelSetup;
use std::path::Path;
use std::sync::Arc;

const MAIN: &str = include_str!("../scenes/main.scene.json");

/// The game as a plugin, for the window, the editor, servers and tests.
#[derive(Clone)]
pub struct VoxelBlocks {
    pub settings: Settings,
    pub content: Arc<Content>,
    /// Whether anyone looks at it. A server doesn't draw.
    pub draws: bool,
    /// Whether the numbers and the hotbar are on the screen.
    pub hud: bool,
}

impl VoxelBlocks {
    /// The game that the command line asks for.
    pub fn new(settings: Settings) -> Result<Self> {
        let content = Arc::new(settings.content()?);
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

    /// The game with its scene loaded.
    pub fn app(self) -> Result<App> {
        let text = match &self.settings.scene {
            Some(file) => std::fs::read_to_string(file)
                .map_err(|e| BlocksError::invalid(format!("{}: {e}", file.display())))?,
            None => MAIN.into(),
        };
        let scene = Scene::from_text(&text).map_err(crate::err)?;
        let settings = self.settings.clone();
        let mut app = App::new();
        app.add_plugins(self);
        let world = app.world_mut();
        let assets = DirAssets(world.resource::<AssetRoot>().0.clone());
        quasar_scene::ecs::instantiate(world, &scene, &assets).map_err(crate::err)?;
        apply(world, &settings)?;
        Ok(app)
    }

    /// What a [`VoxelWorld`] of this game is made of.
    fn make(&self, world: &VoxelWorld) -> (VoxelSetup, Rules) {
        let shape = match world.terrain.as_str() {
            "mountains" => Shape::tall(),
            _ => Shape::classic(),
        };
        world::setup(&self.content, shape, world.seed, self.settings.far_layered)
    }
}

impl Default for VoxelBlocks {
    fn default() -> Self {
        Self::new(Settings::default()).expect("the game's own blocks")
    }
}

/// The game's plugin, for the systems.
#[derive(Resource, Clone)]
struct Game(VoxelBlocks);

impl Plugin for VoxelBlocks {
    fn build(&self, app: &mut App) {
        app.set_clock(Clock::new(60.0, 8))
            .add_plugins(ComponentsPlugin::default())
            .insert_resource(AssetRoot(
                Path::new(env!("CARGO_MANIFEST_DIR")).join("assets"),
            ))
            .add_plugins(VoxelPlugin);
        if self.draws {
            app.add_plugins(StandardRenderPlugin::default());
            VoxelDrawing::of(app.world_mut()).set_show_hidden(!self.settings.occlusion);
        }
        if self.draws && self.hud {
            app.add_systems(Startup, hud::show)
                .add_systems(Frame, hud::update);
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
            .add_systems(FixedTick, play)
            .add_systems(
                TickEnd,
                (prepare, garden_and_water)
                    .chain()
                    .after(VoxelSystems::Load),
            )
            .add_systems(PreFrame, (night_falls, see_far));
        let mut terrains = app.world_mut().resource_mut::<VoxelTerrains>();
        let pool = match self.settings.workers {
            0 => None,
            n => JobPool::new(JobPoolConfig::new(n, 4096)).ok().map(Arc::new),
        };
        for name in ["classic", "mountains"] {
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
            .with_default::<Player>();
    }
}

/// Changes the scene to what the command line asks for, and leaves the rest
/// as it is.
fn apply(world: &mut World, settings: &Settings) -> Result<()> {
    let usual = Settings::default();
    for mut blocks in world.query::<&mut VoxelWorld>().iter_mut(world) {
        if settings.tall {
            blocks.terrain = "mountains".into();
            blocks.height = settings.shape().top() as u32;
        }
        if settings.seed != usual.seed {
            blocks.seed = settings.seed;
        }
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
        for mut look in world.query::<&mut Look>().iter_mut(world) {
            look.fog.ground = 0.06;
            look.fog.ground_height = 26.0;
            look.fog.ground_falloff = 0.3;
            look.fog.glow = 1.2;
        }
    }
    if let Some(path) = &settings.pipeline {
        let file = std::path::absolute(path).map_err(crate::err)?;
        if !file.is_file() {
            let missing = format!("pipeline: there is no file {}", path.display());
            return Err(BlocksError::invalid(missing));
        }
        world.spawn(ShaderPack::new(file.to_string_lossy()));
    }
    Ok(())
}

/// Loads everything around the player and waits for it.
pub fn load(app: &mut App) {
    app.startup();
    load_now(app.world_mut());
    app.world_mut().run_system_cached(prepare).expect("runs");
}

/// The entities of the game that runs (a resource), once its blocks are
/// there.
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
    let (player, at) = entity
        .get_components::<(&Player, &Transform)>()
        .expect("a player");
    (*player, at.translation)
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
#[derive(Resource, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Played(pub u64);

/// Whether it is night (a resource).
#[derive(Resource, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Night(pub bool);

/// Gives a world that has started the rules of this game, and puts the
/// player on its ground.
fn prepare(
    game: Res<Game>,
    worlds: Query<(Entity, &VoxelWorld), Added<Voxels>>,
    mut players: Query<(Entity, &mut Transform), With<Player>>,
    home: Option<Res<Home>>,
    mut commands: Commands,
) {
    let Some((world, settings)) = worlds.iter().next() else {
        return;
    };
    let (_, rules) = game.0.make(settings);
    if let Some((player, mut at)) = players.iter_mut().next() {
        // Not when the blocks changed under it.
        if home.is_none_or(|home| home.player != player) {
            let [x, _, z] = at.translation.floor().as_ivec3().to_array();
            at.translation.y = (rules.terrain.height(x, z) + 1) as f32;
        }
        commands.insert_resource(Home { world, player });
    }
    commands.entity(world).insert((rules, Water::default()));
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

type Blocks<'a> = (&'a mut Voxels, &'a Rules, &'a mut Water);
type Eyes = (With<Camera>, Without<Player>);

/// One tick of the player.
#[allow(clippy::too_many_arguments)]
fn play(
    input: Res<Input>,
    pilot: Res<Pilot>,
    mut next: ResMut<NextInput>,
    mut played: ResMut<Played>,
    mut night: ResMut<Night>,
    mut worlds: Query<Blocks>,
    mut players: Query<(Entity, &mut Player, &mut Transform, Option<&Children>)>,
    mut eyes: Query<&mut Transform, Eyes>,
    mut commands: Commands,
) {
    if input.0.pressed(Key::KeyN) {
        night.0 = !night.0;
    }
    let Some((mut voxels, rules, mut water)) = worlds.iter_mut().next() else {
        return;
    };
    let mut site = Site {
        voxels: &mut voxels,
        rules,
        water: &mut water,
    };
    for (entity, mut player, mut at, children) in players.iter_mut().take(1) {
        let input = match (next.0.take(), *pilot) {
            (Some(input), _) => input,
            (_, Pilot::Keys) => controls(&input),
            (_, Pilot::Script) => world::autoplay_input(played.0),
            (_, Pilot::Travel) => world::travel_input(rules, &player, at.translation),
        };
        site.play(&mut player, &mut at.translation, input);
        let [turn, tilt] = player.turns();
        at.rotation = turn;
        for child in children.into_iter().flatten() {
            if let Ok(mut eyes) = eyes.get_mut(*child) {
                eyes.rotation = tilt;
            }
        }
        match player.target {
            Some(hit) => commands
                .entity(entity)
                .insert(VoxelOutline::around(hit.voxel.to_array())),
            None => commands.entity(entity).remove::<VoxelOutline>(),
        };
    }
    played.0 += 1;
}

/// Builds the showcase's garden when its ground is there, and lets water
/// flow.
fn garden_and_water(
    played: Res<Played>,
    mut worlds: Query<Blocks>,
    mut players: Query<(&mut Player, &mut Transform)>,
) {
    let Some((mut voxels, rules, mut water)) = worlds.iter_mut().next() else {
        return;
    };
    let mut site = Site {
        voxels: &mut voxels,
        rules,
        water: &mut water,
    };
    if let Some((mut player, mut at)) = players.iter_mut().next() {
        site.grow_garden(&mut player, &mut at.translation);
    }
    if played.0.is_multiple_of(FLOW_INTERVAL) {
        site.flow();
    }
}

/// Lets the fog begin and the view end where the blocks do.
fn see_far(
    worlds: Query<&VoxelWorld, Changed<VoxelWorld>>,
    mut looks: Query<&mut Look>,
    mut cameras: Query<&mut Camera>,
) {
    let Some(blocks) = worlds.iter().next() else {
        return;
    };
    let reach = blocks
        .reach()
        .max(((blocks.distance as i32 + 2) * EDGE) as f32);
    for mut look in &mut looks {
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
#[derive(Clone, Copy)]
struct Daylight {
    sky: [f32; 3],
    ambient: [f32; 3],
    sun: [f32; 3],
    intensity: f32,
    sky_brightness: f32,
    darkness: f32,
}

/// A dark blue sky with a faint moon, so that lamps show.
const MOONLIGHT: Daylight = Daylight {
    sky: [0.11, 0.13, 0.2],
    ambient: [0.73; 3],
    sun: [0.55, 0.65, 1.0],
    intensity: 0.05,
    sky_brightness: 0.16,
    darkness: 0.12,
};

/// Changes the scene when [`Night`] does. The day is as the scene has it.
fn night_falls(
    night: Res<Night>,
    mut dark: Local<bool>,
    mut other: Local<Option<Daylight>>,
    mut scene: (
        Query<&mut Camera>,
        Query<&mut Light>,
        Query<&mut Look>,
        Query<&mut VoxelWorld>,
    ),
) {
    if night.0 == *dark {
        return;
    }
    let (cameras, lights, looks, worlds) = &mut scene;
    let (Ok(mut camera), Ok(mut sun), Ok(mut look), Ok(mut blocks)) = (
        cameras.single_mut(),
        lights.single_mut(),
        looks.single_mut(),
        worlds.single_mut(),
    ) else {
        return;
    };
    *dark = night.0;
    let [r, g, b, _] = camera.clear_color;
    let now = Daylight {
        sky: [r, g, b],
        ambient: camera.ambient,
        sun: sun.color,
        intensity: sun.intensity,
        sky_brightness: blocks.sky_brightness,
        darkness: blocks.darkness,
    };
    let then = other.replace(now).unwrap_or(MOONLIGHT);
    let [r, g, b] = then.sky;
    camera.clear_color = [r, g, b, 1.0];
    camera.ambient = then.ambient;
    look.fog.color = then.sky;
    sun.color = then.sun;
    sun.intensity = then.intensity;
    blocks.sky_brightness = then.sky_brightness;
    blocks.darkness = then.darkness;
}

/// Hash of the edited world, its light and the player. Panics like
/// [`home`].
pub fn state_hash(world: &World) -> u64 {
    let (voxels, rules) = home(world);
    let (player, at) = player(world);
    rules.state_hash(voxels, at, &player)
}
