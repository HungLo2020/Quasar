//! Quasar's integrated engine layer in one dependency.
//!
//! `quasar` re-exports the runtime ([`runtime`]) and ECS ([`ecs`]), which are
//! always present, and every other Quasar crate behind a Cargo feature of
//! the same name (`render-3d` is `render_3d`, `vulkanic-gal` is `gal`).
//! `full` enables everything but `gamepads`, which needs a system library to
//! build on Linux, and `system-fonts`. Every crate stays usable on its own;
//! this crate only gathers them.
//!
//! ```toml
//! [dependencies]
//! quasar = { git = "https://github.com/HungLo2020/Quasar", features = ["tools", "render-3d"] }
//! ```
//!
//! ```no_run
//! use quasar::prelude::*;
//!
//! #[derive(Component)]
//! struct Spin(f32);
//!
//! let mut app = App::new();
//! app.add_systems(Startup, |mut c: Commands| { c.spawn(Spin(0.0)); })
//!     .add_systems(FixedTick, |mut q: Query<&mut Spin>| for mut s in &mut q { s.0 += 0.1; });
//! std::process::exit(run_headless(app, HeadlessRun::fixed(100, std::time::Duration::from_millis(50))));
//! ```

pub use quasar_ecs as ecs;
pub use quasar_runtime as runtime;

#[cfg(feature = "animation")]
pub use quasar_animation as animation;
#[cfg(feature = "app")]
pub use quasar_app as app;
#[cfg(feature = "assets")]
pub use quasar_assets as assets;
#[cfg(feature = "audio")]
pub use quasar_audio as audio;
#[cfg(feature = "components")]
pub use quasar_components as components;
#[cfg(feature = "config")]
pub use quasar_config as config;
#[cfg(feature = "cook")]
pub use quasar_cook as cook;
#[cfg(feature = "core")]
pub use quasar_core as core;
#[cfg(feature = "decide")]
pub use quasar_decide as decide;
#[cfg(feature = "desktop-services")]
pub use quasar_desktop as desktop_services;
#[cfg(feature = "diagnostics")]
pub use quasar_diagnostics as diagnostics;
#[cfg(feature = "document")]
pub use quasar_document as document;
#[cfg(feature = "editor")]
pub use quasar_editor as editor;
#[cfg(feature = "frame")]
pub use quasar_frame as frame;
#[cfg(feature = "http")]
pub use quasar_http as http;
#[cfg(feature = "icons")]
pub use quasar_icons as icons;
#[cfg(feature = "input")]
pub use quasar_input as input;
#[cfg(feature = "jobs")]
pub use quasar_jobs as jobs;
#[cfg(feature = "liquid")]
pub use quasar_liquid as liquid;
#[cfg(feature = "lsp")]
pub use quasar_lsp as lsp;
#[cfg(feature = "math")]
pub use quasar_math as math;
#[cfg(feature = "memory")]
pub use quasar_memory as memory;
#[cfg(feature = "nav")]
pub use quasar_nav as nav;
#[cfg(feature = "net")]
pub use quasar_net as net;
#[cfg(any(feature = "render-3d", feature = "sky"))]
pub use quasar_outdoors as outdoors;
#[cfg(any(feature = "particles", feature = "render-3d"))]
pub use quasar_particles as particles;
#[cfg(any(feature = "physics-2d", feature = "physics-3d"))]
pub use quasar_physics as physics;
#[cfg(feature = "pictures")]
pub use quasar_pictures as pictures;
#[cfg(feature = "process")]
pub use quasar_process as process;
#[cfg(feature = "profile")]
pub use quasar_profile as profile;
#[cfg(feature = "reflect")]
pub use quasar_reflect as reflect;
#[cfg(feature = "render-2d")]
pub use quasar_render_2d as render_2d;
#[cfg(feature = "render-3d")]
pub use quasar_render_3d as render_3d;
#[cfg(feature = "render-graph")]
pub use quasar_render_graph as render_graph;
#[cfg(feature = "render")]
pub use quasar_render_standard as render_standard;
#[cfg(feature = "render-voxel")]
pub use quasar_render_voxel as render_voxel;
#[cfg(feature = "replicate")]
pub use quasar_replicate as replicate;
#[cfg(feature = "scene")]
pub use quasar_scene as scene;
#[cfg(feature = "shader-graph")]
pub use quasar_shader_graph as shader_graph;
#[cfg(feature = "sim")]
pub use quasar_sim as sim;
#[cfg(feature = "spatial")]
pub use quasar_spatial as spatial;
#[cfg(feature = "storage")]
pub use quasar_storage as storage;
#[cfg(feature = "syntax")]
pub use quasar_syntax as syntax;
#[cfg(feature = "systems")]
pub use quasar_systems as systems;
#[cfg(feature = "terminal")]
pub use quasar_terminal as terminal;
#[cfg(feature = "terrain")]
pub use quasar_terrain as terrain;
#[cfg(feature = "test")]
pub use quasar_test as test;
#[cfg(feature = "text")]
pub use quasar_text as text;
#[cfg(feature = "text-view")]
pub use quasar_text_view as text_view;
#[cfg(feature = "tilemap")]
pub use quasar_tilemap as tilemap;
#[cfg(feature = "tools")]
pub use quasar_tools as tools;
#[cfg(feature = "ui")]
pub use quasar_ui as ui;
#[cfg(feature = "voxel")]
pub use quasar_voxel as voxel;
#[cfg(feature = "voxel-mesh")]
pub use quasar_voxel_mesh as voxel_mesh;
#[cfg(feature = "voxel-view")]
pub use quasar_voxel_view as voxel_view;
#[cfg(feature = "voxel-world")]
pub use quasar_voxel_world as voxel_world;
#[cfg(feature = "window")]
pub use quasar_window as window;
#[cfg(feature = "world")]
pub use quasar_world as world;
#[cfg(feature = "gal")]
pub use vulkanic_gal as gal;

/// The runtime prelude (which includes the ECS prelude), plus the tools and
/// test harness when enabled.
pub mod prelude {
    #[cfg(feature = "behaviour-trees")]
    pub use quasar_components::BehaviourTree;
    #[cfg(feature = "property-clips")]
    pub use quasar_components::PropertyClips;
    #[cfg(any(feature = "render", feature = "sprites"))]
    pub use quasar_components::animator::{Animator, AnimatorClip, AnimatorState};
    #[cfg(feature = "models")]
    pub use quasar_components::bones::{
        BoneChange, BoneLimit, LimbOf, Limbs, MovesBone, Ragdoll, RagdollPart, RootMotion,
        RootMoved, RootMoves,
    };
    #[cfg(feature = "models")]
    pub use quasar_components::layers::{AnimationEvents, AnimationLayers};
    #[cfg(feature = "render")]
    pub use quasar_components::light2d::{BlocksLight, Light2d, LightWalls, Lighting2d};
    #[cfg(feature = "render")]
    pub use quasar_components::look::{
        EdgeSmoothing, Fog, Look, LookQuality, MeshDetail, PackValue, RenderScale, ShaderPack,
        ShadowQuality, ToneCurve,
    };
    #[cfg(feature = "render")]
    pub use quasar_components::material::{
        BouncedLight, Lighting3d, Material, MaterialFile, ParameterValue, ReflectionProbe,
        ReflectionRefresh,
    };
    #[cfg(feature = "render")]
    pub use quasar_components::particles::{ParticleEffect, Particles};
    #[cfg(any(feature = "render", feature = "sprites"))]
    pub use quasar_components::render::{
        Animation, AnimationState, Camera, Light, LightKind, Mesh, OnBone, Projection, Shape,
        Sprite, Text,
    };
    #[cfg(any(feature = "physics-2d", feature = "physics-3d"))]
    pub use quasar_components::seat::{Seat, Sitting};
    #[cfg(any(feature = "render", feature = "sprites"))]
    pub use quasar_components::sprites::{AnimationEvent, SpriteClip, SpriteSheet};
    #[cfg(feature = "game-ui")]
    pub use quasar_components::ui::{
        UiAction, UiActionKind, UiAlign, UiAnchor, UiBar, UiBlend, UiButton, UiChoice, UiDrag,
        UiDragStep, UiDragged, UiDrop, UiEffect, UiLabel, UiLayout, UiPanel, UiPicture, UiPlace,
        UiSettings, UiSlider, UiTextBox, UiTip, UiToggle,
    };
    #[cfg(feature = "physics-3d")]
    pub use quasar_components::vehicle::{ChaseCamera, Vehicle, VehicleState, Wheel, WheelState};
    #[cfg(feature = "components")]
    pub use quasar_components::{
        AimAt, AimBarrel, AimMount, AimTarget, Aimed, AssetRoot, BehaviourAppExt, BehaviourSystems,
        Behaviours, CameraPicture, ComponentsPlugin, Dice, DrawnTransforms, Floats, FollowCamera,
        GlobalTransform, Hidden, InLevel, InLiquid, KeepsAwake, Kind, Level, LevelCommands, Levels,
        Motion, MovingOrigin, OriginAppExt, OriginMoved, Origins, Persistent, PictureRefresh,
        Preloads, Resting, SmoothMotion, Transform, Turn, Turns, ViewedLevel, WorldPosition,
    };
    #[cfg(feature = "input")]
    pub use quasar_input::{GamepadAxis, GamepadButton, Key, MouseButton, Vibration};
    #[cfg(feature = "math")]
    pub use quasar_math::{Quat, Vec2, Vec3};
    #[cfg(any(feature = "render-3d", feature = "sky"))]
    pub use quasar_outdoors as outdoors;
    #[cfg(any(feature = "particles", feature = "render-3d"))]
    pub use quasar_particles as particles;
    #[cfg(feature = "reflect")]
    pub use quasar_reflect::{ReflectExt, ReflectRemotePlugin, TypeRegistry};
    #[cfg(feature = "render")]
    pub use quasar_render_standard::StandardRenderPlugin;
    pub use quasar_runtime::prelude::*;
    #[cfg(feature = "behaviour-trees")]
    pub use quasar_systems::behaviour_trees::{
        Act, BehaviourTreeAppExt, BehaviourTreePlugin, BehaviourTreeState, BehaviourTrees, Fact,
        Outcome,
    };
    #[cfg(feature = "content")]
    pub use quasar_systems::content::{Content, ContentPlugin};
    #[cfg(feature = "terrain")]
    pub use quasar_systems::foliage::{
        Foliage, FoliageQuality, FoliageView, LoosePlant, TerrainPlants,
    };
    #[cfg(feature = "multiplayer")]
    pub use quasar_systems::multiplayer::{
        Ask, Asked, EachPlayer, Elsewhere, LeastDelay, Mine, Multiplayer, MultiplayerAppExt,
        MultiplayerEnded, MultiplayerPlugin, MultiplayerSettings, MultiplayerSystems, Owner,
        PlayerId, PlayerJoined, PlayerLeft, Remembered, Replica, Shared, Tell, decides,
    };
    #[cfg(all(
        feature = "navigation",
        any(feature = "physics-2d", feature = "physics-3d")
    ))]
    pub use quasar_systems::navigation::{
        Agent, AgentState, AgentStatus, AgentTarget, LinkCrossing, LinkLeft, LinkReached, NavLink,
        Navigation, NavigationPlugin, NavigationSettings, NavigationSystems,
    };
    #[cfg(any(feature = "physics-2d", feature = "physics-3d"))]
    pub use quasar_systems::physics::{
        Body, BodyKind, Character, CharacterState, Collider, ColliderShape, Force, Joint,
        JointKind, Physics, PhysicsPlugin, PhysicsSettings, PhysicsSystems, Tie, Touch, Touching,
        Velocity,
    };
    #[cfg(feature = "scene")]
    pub use quasar_systems::prefabs::SpawnPrefab;
    #[cfg(feature = "saves")]
    pub use quasar_systems::saves::{
        GameLoaded, GameSaved, SaveFailed, Saves, SavesPlugin, Sleepers,
    };
    #[cfg(feature = "scene")]
    pub use quasar_systems::scenes::{
        Keep, LoadingState, OfScene, SceneAppExt, SceneFailed, SceneReady, Scenes, ScenesPlugin,
    };
    #[cfg(feature = "sky")]
    pub use quasar_systems::sky::{
        Atmosphere, DayTime, Sky, SkyBody, SkyColors, SkyNow, SkyPlugin, Wind,
    };
    #[cfg(feature = "sound")]
    pub use quasar_systems::sound::{
        Sound, SoundListener, SoundPlugin, SoundSettings, SoundState, Sounds,
    };
    #[cfg(any(feature = "render", feature = "sprites"))]
    pub use quasar_systems::sprites::SpritePlugin;
    #[cfg(feature = "terrain")]
    pub use quasar_systems::terrain::{
        Terrain, TerrainGenerators, TerrainLand, TerrainPlugin, TerrainView,
    };
    #[cfg(all(feature = "liquid", feature = "systems", feature = "tilemap"))]
    pub use quasar_systems::tilemap::{Liquid, LiquidReached, LiquidsMet, TileLiquids};
    #[cfg(all(feature = "systems", feature = "tilemap"))]
    pub use quasar_systems::tilemap::{
        LiquidTouched, TileChunk, TileChunkLoaded, TileChunkUnloaded, TileGenerator,
        TileGenerators, TileGrid, TileMap, TileMapFiles, TileMapPlugin, TileViewer, TileWorld,
        TileWorldState,
    };
    #[cfg(feature = "game-ui")]
    pub use quasar_systems::ui::{UiPlugin, UiScreen, UiSystems};
    #[cfg(feature = "voxel-world")]
    pub use quasar_systems::voxel::{
        BlockSet, VoxelLoading, VoxelOutline, VoxelPlugin, VoxelProblem, VoxelSetup, VoxelSystems,
        VoxelTerrains, VoxelViewer, VoxelWorld, Voxels,
    };
    #[cfg(feature = "water")]
    pub use quasar_systems::water::{
        RiverPoint, Water, WaterPlugin, WaterQuality, WaterSurface, Waters,
    };
    #[cfg(feature = "terrain")]
    pub use quasar_terrain::{Brush, Stroke};
    #[cfg(feature = "test")]
    pub use quasar_test::{InputScript, LockStep, ScriptedInputPlugin, VerifyExt, run_until};
    #[cfg(feature = "tools")]
    pub use quasar_tools::{
        ConsoleExt, CvarFlags, Cvars, RemoteControlPlugin, RemoteExt, ToolsPlugin,
    };
    #[cfg(feature = "world")]
    pub use quasar_world::{Cell, LevelId};
}
