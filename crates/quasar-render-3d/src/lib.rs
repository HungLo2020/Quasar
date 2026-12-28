//! Caller-owned mesh rendering using upstream wgpu types through VulkanicGAL.
mod bindings;
mod bounce_mesh;
mod bounce_scene;
mod bounced;
mod camera;
mod clusters;
mod cookie;
mod decals;
mod falling;
mod fog;
#[cfg(feature = "terrain")]
mod foliage;
#[cfg(feature = "terrain")]
mod foliage_shapes;
mod forward;
mod indirect;
mod levels;
mod lighting;
mod lit_group;
mod look;
mod material_shader;
mod mesh;
#[cfg(feature = "model-assets")]
mod model_assets;
mod models;
mod occlusion;
mod outline;
mod particles;
mod picture_array;
mod pipelines;
mod post;
mod primitives;
mod program;
mod props;
mod records;
mod rescale;
mod scene_copy;
mod scene_target;
mod screen;
mod screen_reflections;
mod shadow_atlas;
mod shadow_pass;
mod shadows;
mod skinning;
mod sky;
mod submission;
mod surface;
mod temporal;
#[cfg(feature = "terrain")]
mod terrain;
mod transparent;
mod volumetric;
mod water;
use bindings::{buffer, bytes, image_entry, sampler_entry, shadow_sampler, storage_entry};
pub use bounce_mesh::BounceMesh;
pub use bounced::{BOUNCE_STEP, BounceGrid, BounceScene, BounceThing, BouncedLightRenderer};
use camera::inverse;
pub use camera::{Camera3D, LitCamera3D};
pub use clusters::{LightClusters, LightGrid, cluster_lights};
pub use cookie::{CookiePattern, LightCookie};
pub use decals::{Decal, DecalRenderer};
pub use falling::{Falling, FallingKind, FallingRenderer, RoofMap};
pub use fog::{Fog, HeightFog};
#[cfg(feature = "terrain")]
pub use foliage::{
    FoliageRenderer, FoliageScene, FoliageStats, PlantAmount, PlantGroup, PlantLook,
};
#[cfg(feature = "terrain")]
pub use foliage_shapes::{PlantMesh, PlantPart};
pub use forward::scene::{
    MAX_SCENE_LEVELS, MeshScene, SceneMesh, SceneMeshId, ScenePass, SceneShown,
};
use forward::{Core3D, Input};
pub use forward::{Draw3D, Material, PassOptions, Prepared3D, RenderState3D, RenderStats};
pub use indirect::{
    BounceLevel, BouncedLightBinding, IndirectLight, MAX_BOUNCE_LEVELS, ROOM_FACES, Room, SkyLight,
    Surroundings, SurroundingsRenderer,
};
pub use levels::{PictureScale, pick_level};
pub use lighting::{
    Attenuation, ColorSpace, DEFAULT_LIT_FRAGMENT_SHADER, FULL_LIGHTING_WGSL, LIGHTING_WGSL,
    LIGHTS_BINDING, Light, Lighting, LightingOptions, LitMaterial, LitPassOptions,
    SHADOW_RECORDS_BINDING, SHADOW_SAMPLER_BINDING, SHADOW_TEXTURE_BINDING, ShadingModel,
    ToonSettings, chosen_light, empty_lighting_bytes, encode_lighting, encode_lighting_with,
    glass_opacity,
};
pub use lit_group::LitGroup;
pub use look::SceneLook;
pub use material_shader::{
    CompiledShader, MATERIAL_WGSL, MAX_SHADER_TEXTURES, MaterialShader, MaterialShaderError,
    ParameterKind, ShaderMaterial, ShaderParameter,
};
use mesh::mirrored;
pub use mesh::{Mesh, MeshFacePolicy, Vertex};
#[cfg(feature = "model-assets")]
pub use model_assets::{
    MaterialConversion, ModelUploadOptions, UploadedModel, UploadedTexture, classic_shine,
    finish_image,
};
pub use models::{
    ModelBuffer, ModelChanges, ModelDraws, ModelId, ModelPlacer, ModelRange, PlacedModels,
    VertexLayout,
};
pub use occlusion::{AmbientOcclusion, OcclusionSettings};
pub use outline::{MAX_OUTLINE_STYLES, OutlineDraw, OutlineRenderer, OutlineStyle};
pub use particles::{ParticleCamera, ParticleSystem};
pub use picture_array::{Pixels, picture_array};
pub use pipelines::{BuildFailure, BuiltPipelines, Installed, PipelineBuild, PipelineRequest};
pub use post::{
    BloomSettings, ColorGrade, OutputEncoding, PostChain, PostSettings, Tonemap, VignetteSettings,
};
pub use primitives::MeshData;
pub use program::{PassTarget, ProgramSource, SharedSource};
pub use props::{
    MAX_PROP_CELLS, MAX_PROP_LODS, PreparedProps, PropCull, PropInstance, PropKindId, PropMeshId,
    PropPassOptions, PropRenderer, PropSet, PropShading, PropStats, PropView,
};
pub(crate) use quasar_frame::validation_scope as checked;
pub use quasar_frame::{BindingKind, PassFormats, PassSampler, ProgramBindings};
use quasar_frame::{Gpu, GpuSteps, GraphicsResult, RenderTarget, bind_entries, error, texture_2d};
/// Shared math types and conventions (re-exported for convenience).
pub use quasar_math;
pub use records::{
    PassDepth, RecordBatch, RecordDraw, RecordPass, RecordProgram, RecordProgramId, RecordRenderer,
    RecordStats, RecordVertices,
};
pub use rescale::Rescaler;
pub use scene_copy::SceneCopy;
pub use scene_target::{SCENE_FORMAT, SceneTarget};
pub use screen::{EdgeSettings, GodRaySource, GodRays, ScreenEffects};
pub use screen_reflections::{ScreenReflections, ScreenReflectionsBinding};
pub use shadow_atlas::{
    AtlasConfig, AtlasMap, AtlasRequest, DrawnMap, PreparedAtlas, SMALLEST_MAP, ShadowAtlas,
};
pub use shadows::{
    MAX_SHADOW_MAPS, PreparedShadows, ShadowBinding, ShadowCaster, ShadowConfig, ShadowFilter,
    ShadowRenderState3D, ShadowSettings, ShadowStats, ShadowTarget, ShadowView,
};
pub use skinning::{
    MAX_JOINTS, SkinInfluence, SkinnedCrowd, SkinnedMesh, SkinningPass, skin_vertices,
};
pub use sky::{SKY_WGSL, SkyRenderer, SkyScene};
use std::collections::{BTreeMap, HashMap};
use submission::Visibility;
pub use submission::{MAX_INSTANCES, RenderWork, SubmissionConfig};
pub use surface::{
    DEFAULT_SURFACE_FRAGMENT_SHADER, EmissiveMap, FinishMap, NormalMap, SurfaceDraw3D,
    SurfaceMaterial, SurfaceRenderState3D,
};
pub use temporal::{Moved, MovedShape, Temporal, TemporalFrame};
#[cfg(feature = "terrain")]
pub use terrain::{TerrainRenderer, TerrainScene, TerrainStats};
pub use transparent::{BlendMode, SurfaceTransparentDraw3D, sort_back_to_front};
pub use volumetric::{VolumetricFog, VolumetricFogSettings};
use vulkanic_gal::util::DeviceExt;
use vulkanic_gal::*;
pub use water::{WaterRenderer, WaterScene};
