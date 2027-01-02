//! Shared engine components: the data every game's entities have in common,
//! so tools, scenes, streaming and replication can work with any game.
//!
//! * [`transform`]: `Transform` and `GlobalTransform` with deterministic
//!   hierarchy propagation over `ChildOf`/`Children`.
//! * [`kind`]: entities that are made from a file by name (`Kind`).
//! * [`level`]: several places at once (`Level`), such as dimensions and
//!   houses, whose things never meet.
//! * [`level_order`]: the entities of each level in the order they came to it.
//! * [`behaviour`]: small things that objects do, one entity after the
//!   other, in an exact order.
//! * [`behaviour_tree`]: what a character does, from a file (`BehaviourTree`),
//!   run by `quasar-systems`.
//! * [`motion`]: what ticks move is drawn smoothly between them.
//! * [`multiplayer`]: what everyone in a game sees (`Shared`), and whose it
//!   is (`EachPlayer`, `Owner`), acted on by `quasar-systems`.
//! * [`save`]: which entities are saved with the game (`Persistent`).
//! * [`render`]: what entities look like (`Camera`, `Mesh`, `Animation`, `Sprite`,
//!   `Light`, `Text`), drawn by the standard render plugin in
//!   `quasar-render-standard`.
//! * [`animator`]: which animation plays, by rules (`Animator`).
//! * [`physics`]: how entities move and collide (`Body`, `Collider`,
//!   `Character`, `Joint`), moved by the physics plugin in
//!   `quasar-systems`.
//! * [`sound`]: what the game sounds like (`Sound`), played by the sound
//!   plugin in `quasar-systems`.
//! * [`ui`]: what is on the screen in front of the game (`UiPanel`, `UiLabel`,
//!   `UiButton` and others), run by the UI plugin in
//!   `quasar-systems`.
//! * [`light2d`]: light and darkness in 2D scenes.
//! * [`liquid`]: what floats and swims (`Floats`).
//! * [`voxel`]: worlds of blocks (`VoxelWorld`), run by the voxel plugin in
//!   `quasar-systems`.
//! * [`tilemap`]: maps made of tiles (`TileMap`), loaded and made solid by
//!   `quasar-systems`.
//! * [`terrain`]: large smooth landscapes (`Terrain`, `Foliage`), run by
//!   `quasar-systems`.
//! * [`sky`]: the sky, the time of day and what is in the air (`Sky`,
//!   `DayTime`, `Atmosphere`), run by `quasar-systems`.
//! * [`water`]: seas, lakes and rivers (`Water`), run by `quasar-systems`.
//! * [`material`]: what things are made of (`Material`) and realistic light
//!   (`Lighting3d`, `BouncedLight`, `ReflectionProbe`), drawn by the standard render plugin.
//! * [`look`]: fog, bloom and colors (`Look`), drawn by the standard render
//!   plugin.
//! * [`navigation`]: what finds its own way (`Agent`), moved by
//!   `quasar-systems`.
//! * [`particles`]: smoke, sparks and rain (`Particles`), simulated by
//!   `quasar-systems` and drawn by the standard render plugin.
//! * [`camera_picture`]: cameras that draw into a picture (`CameraPicture`)
//! * [`follow`]: a 2D camera that keeps up with a node (`FollowCamera`)
//! * [`seat`]: places to sit (`Seat`, `Sitting`), run by `quasar-systems`.
//! * [`vehicle`]: cars and rovers (`Vehicle`, `Wheel`) and a camera that keeps
//!   up.
//! * [`view`]: which camera the player looks through.
//! * [`assets`]: where the game's asset files are.
//!
//! [`ComponentsPlugin`] registers the types and adds transform propagation,
//! smooth movement, levels, behaviours and the moving origin.

/// Lets a component that holds a library's own type be used like it.
macro_rules! is_like {
    ($component:ty, $library:ty) => {
        impl std::ops::Deref for $component {
            type Target = $library;
            fn deref(&self) -> &$library {
                &self.0
            }
        }

        impl std::ops::DerefMut for $component {
            fn deref_mut(&mut self) -> &mut $library {
                &mut self.0
            }
        }

        impl From<$library> for $component {
            fn from(it: $library) -> Self {
                Self(it)
            }
        }
    };
}
use is_like;

pub mod aim;
pub mod animator;
pub mod assets;
pub mod behaviour;
pub mod behaviour_tree;
pub mod bones;
pub mod camera_picture;
pub mod follow;
pub mod hidden;
pub mod kind;
pub mod layers;
pub mod level;
pub mod level_order;
pub mod light2d;
pub mod liquid;
pub mod look;
pub mod material;
pub mod motion;
pub mod multiplayer;
pub mod navigation;
pub mod particles;
pub mod physics;
pub mod position;
pub mod property_clips;
pub mod render;
pub mod save;
pub mod seat;
pub mod sky;
pub mod sound;
pub mod sprites;
pub mod terrain;
pub mod tilemap;
pub mod transform;
pub mod ui;
pub mod vehicle;
pub mod view;
pub mod voxel;
pub mod water;

pub use aim::{AimAt, AimBarrel, AimMount, AimTarget, Aimed};
pub use animator::{Animator, AnimatorClip, AnimatorState};
pub use assets::{AssetRoot, Preloads};
pub use behaviour::{
    BehaviourAppExt, BehaviourCost, BehaviourInfo, BehaviourSystems, Behaviours, Dice, Turn, Turns,
};
pub use behaviour_tree::BehaviourTree;
pub use bones::{
    BoneChange, BoneLimit, LimbOf, Limbs, Limp, MovesBone, Ragdoll, RagdollPart, RootMotion,
    RootMoved, RootMoves,
};
pub use camera_picture::{CameraPicture, PictureRefresh};
pub use follow::FollowCamera;
pub use hidden::{Hidden, OutOfSight};
pub use kind::Kind;
pub use layers::{AnimationEvents, AnimationLayers, LayerState};
pub use level::{InLevel, KeepsAwake, Level, LevelCommands, Levels, Resting, ViewedLevel};
pub use light2d::{BlocksLight, Light2d, LightWalls, Lighting2d};
pub use liquid::{Floats, InLiquid, LiquidTouched};
pub use look::{
    EdgeSmoothing, Fog, Look, LookQuality, MeshDetail, PackValue, RenderScale, ShaderPack,
    ShadowQuality, ToneCurve,
};
pub use material::{
    BouncedLight, Lighting3d, Material, MaterialFile, ParameterValue, ReflectionProbe,
    ReflectionRefresh,
};
pub use motion::{DrawnTransforms, Motion, MotionSystems, SmoothMotion};
pub use multiplayer::{EachPlayer, Elsewhere, Mine, Owner, PlayerId, SeenByOthers, Shared};
pub use navigation::{Agent, AgentState, AgentStatus, AgentTarget, NavLink};
pub use particles::{ParticleEffect, Particles};
pub use position::{MovingOrigin, OriginAppExt, OriginMoved, Origins, WorldPosition};
pub use property_clips::PropertyClips;
pub use render::{
    Animation, AnimationState, Camera, Light, LightKind, Mesh, OnBone, PreviewAnimations,
    PreviewEye, Projection, Shape, Sprite, Text,
};
pub use save::Persistent;
pub use seat::{Seat, Sitting};
pub use sky::{Atmosphere, DayTime, Sky, SkyBody, SkyColors, Wind};
pub use sprites::{AnimationEvent, SpriteClip, SpriteSheet};
pub use terrain::{Foliage, FoliageQuality, LoosePlant, Terrain};
pub use tilemap::{TileMap, TileViewer, TileWorld};
pub use transform::{GlobalTransform, Transform, propagate_transforms};
pub use vehicle::{ChaseCamera, Vehicle, VehicleState, Wheel, WheelState};
pub use view::{PictureCameras, Viewpoint};
pub use voxel::{VoxelViewer, VoxelWorld};
pub use water::{Water, WaterQuality};

use quasar_ecs::prelude::*;
use quasar_reflect::TypeRegistry;
use quasar_runtime::{AfterTick, App, Extract, Plugin, PostTick, PreFrame, PreTick, TickEnd};

/// Registers the shared components with the type registry, propagates
/// transforms at the end of every tick and frame, and draws movement smoothly
/// between ticks ([`motion`]).
pub struct ComponentsPlugin;

impl Plugin for ComponentsPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<TypeRegistry>()
            .add_systems(PostTick, propagate_transforms)
            .init_resource::<SmoothMotion>()
            .init_resource::<DrawnTransforms>()
            .add_systems(PreTick, motion::before_tick)
            .add_systems(TickEnd, motion::after_tick)
            .add_systems(PreFrame, motion::frame_transforms)
            .add_systems(
                Extract,
                (motion::extract_transforms, hidden::hide).in_set(MotionSystems),
            );
        level::add(app);
        behaviour::add_to(app);
        app.init_resource::<Origins>()
            .add_systems(AfterTick, position::follow.in_set(position::OriginSystems))
            .follow_origin(Agent::shift)
            .follow_origin(AgentState::shift);
        let mut registry = app.world_mut().resource_mut::<TypeRegistry>();
        registry
            .register_component::<Transform>()
            .with_default::<Transform>()
            .register_component::<WorldPosition>()
            .with_default::<WorldPosition>()
            .register_component::<MovingOrigin>()
            .with_default::<MovingOrigin>()
            .register_component::<Persistent>()
            .register_component::<OnlyIn>()
            .register_component::<Level>()
            .with_default::<Level>()
            .register_component::<KeepsAwake>()
            .with_default::<KeepsAwake>()
            .register_component::<Shared>()
            .with_default::<Shared>()
            .register_component::<EachPlayer>()
            .with_default::<EachPlayer>()
            .register_component::<Owner>()
            .register_component::<SeenByOthers>()
            .with_default::<SeenByOthers>()
            .register_component::<Hidden>()
            .with_default::<Hidden>()
            .register_component::<CameraPicture>()
            .with_default::<CameraPicture>()
            .register_component::<Camera>()
            .with_default::<Camera>()
            .register_component::<Mesh>()
            .with_default::<Mesh>()
            .register_component::<Material>()
            .with_default::<Material>()
            .register_component::<Lighting3d>()
            .with_default::<Lighting3d>()
            .register_component::<BouncedLight>()
            .with_default::<BouncedLight>()
            .register_component::<ReflectionProbe>()
            .with_default::<ReflectionProbe>()
            .register_component::<Animation>()
            .with_default::<Animation>()
            .register_state::<AnimationState>()
            .register_component::<AnimationLayers>()
            .with_default::<AnimationLayers>()
            .register_component::<AnimationEvents>()
            .with_default::<AnimationEvents>()
            .register_component::<BehaviourTree>()
            .with_default::<BehaviourTree>()
            .register_component::<PropertyClips>()
            .with_default::<PropertyClips>()
            .register_component::<OnBone>()
            .with_default::<OnBone>()
            .register_component::<MovesBone>()
            .with_default::<MovesBone>()
            .register_component::<RootMotion>()
            .with_default::<RootMotion>()
            .register_state::<RootMoved>()
            .register_component::<Ragdoll>()
            .with_default::<Ragdoll>()
            .register_component::<Animator>()
            .with_default::<Animator>()
            .register_component::<Sprite>()
            .with_default::<Sprite>()
            .register_component::<TileMap>()
            .with_default::<TileMap>()
            .register_component::<Terrain>()
            .with_default::<Terrain>()
            .register_component::<Foliage>()
            .with_default::<Foliage>()
            .register_component::<LoosePlant>()
            .with_default::<LoosePlant>()
            .register_resource::<FoliageQuality>()
            .with_default::<FoliageQuality>()
            .register_component::<Sky>()
            .with_default::<Sky>()
            .register_component::<DayTime>()
            .with_default::<DayTime>()
            .register_component::<Atmosphere>()
            .with_default::<Atmosphere>()
            .register_component::<Water>()
            .with_default::<Water>()
            .register_resource::<WaterQuality>()
            .with_default::<WaterQuality>()
            .register_component::<TileWorld>()
            .with_default::<TileWorld>()
            .register_component::<TileViewer>()
            .with_default::<TileViewer>()
            .register_component::<VoxelWorld>()
            .with_default::<VoxelWorld>()
            .register_component::<VoxelViewer>()
            .with_default::<VoxelViewer>()
            .register_component::<voxel::VoxelOutline>()
            .with_default::<voxel::VoxelOutline>()
            .register_component::<Particles>()
            .with_default::<Particles>()
            .register_component::<Look>()
            .with_default::<Look>()
            .register_component::<ShaderPack>()
            .with_default::<ShaderPack>()
            .register_resource::<LookQuality>()
            .with_default::<LookQuality>()
            .register_resource::<EdgeSmoothing>()
            .with_default::<EdgeSmoothing>()
            .register_resource::<RenderScale>()
            .with_default::<RenderScale>()
            .register_resource::<ShadowQuality>()
            .with_default::<ShadowQuality>()
            .register_resource::<MeshDetail>()
            .with_default::<MeshDetail>()
            .register_component::<Light>()
            .with_default::<Light>()
            .register_component::<Lighting2d>()
            .with_default::<Lighting2d>()
            .register_component::<AimMount>()
            .with_default::<AimMount>()
            .register_component::<AimBarrel>()
            .with_default::<AimBarrel>()
            .register_component::<FollowCamera>()
            .with_default::<FollowCamera>()
            .register_component::<Light2d>()
            .with_default::<Light2d>()
            .register_component::<Floats>()
            .with_default::<Floats>()
            .register_component::<BlocksLight>()
            .with_default::<BlocksLight>()
            .register_component::<Text>()
            .with_default::<Text>();
        quasar_reflect::register_engine_types(&mut registry);
    }
}
