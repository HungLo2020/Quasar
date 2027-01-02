# The 3D rendering library

`quasar-render-3d` draws lit 3D meshes, shadows, models and effects without the
ECS or the standard renderer. Use it when you have your own scene structure, or
when you want to choose the passes of a frame yourself. If you use components,
[3D rendering](rendering-3d.md) covers the same features with less code.
For a custom pass inside the standard renderer rather than a renderer of your
own, see [The renderer](render-graph.md).

| Task | Sections |
| --- | --- |
| Set up a device and renderer | [A first picture](#a-first-picture), [The graphics device](#the-graphics-device), [Choosing a renderer](#choosing-a-renderer) |
| Draw a lit scene | [Meshes](#meshes), [Lights](#lights), [Materials](#materials), [Shadows](#shadows) |
| Draw models and characters | [Loading models](#loading-models), [Animated characters](#animated-characters) |
| Choose effects and image quality | [Transparency](#transparency), [HDR, bloom and tone mapping](#hdr-bloom-and-tone-mapping), [Fog and effects](#fog-and-effects) |
| Optimize or extend drawing | [Drawing many objects](#drawing-many-objects), [Your own shaders](#your-own-shaders), [Features](#features) |

```toml
[dependencies]
quasar-render-3d = { git = "https://github.com/HungLo2020/Quasar" }
quasar-frame = { git = "https://github.com/HungLo2020/Quasar", features = ["native", "png"] }
quasar-math = { git = "https://github.com/HungLo2020/Quasar" }
```

In the `quasar` crate the feature is `render-3d` and the module
`quasar::render_3d`.

## A first picture

This program draws a lit cube and saves it as a PNG:

```rust
use quasar_frame::{render_offscreen, rgba8_texture, Gpu};
use quasar_math::{look_at, perspective, Mat4, Vec3};
use quasar_render_3d::{
    ColorSpace, Light, Lighting, LitCamera3D, LitMaterial, MeshData, PassOptions,
    SurfaceDraw3D, SurfaceMaterial, SurfaceRenderState3D,
};

let gpu = Gpu::headless()?;
let cube = MeshData::cube().upload(&gpu)?;
let (_texture, white) = rgba8_texture(&gpu, "white", 1, 1, &[255; 4])?;
// Up to 32 lights and 4 shadow maps.
let mut renderer = SurfaceRenderState3D::new(&gpu, 32, 4)?;

let eye = Vec3::new(2.0, 2.0, 4.0);
let view = look_at(eye, Vec3::ZERO, Vec3::Y).unwrap();
let projection = perspective(1.0, 16.0 / 9.0, 0.1, 100.0).unwrap();
let camera = LitCamera3D { view_projection: projection * view, position: eye.to_array() };
let sun = Light::Directional { direction: [-0.5, -1.0, -0.3], color: [1.0; 3], intensity: 1.0 };

let picture = render_offscreen(&gpu, 1280, 720, |gpu, target| {
    let mut material = LitMaterial::textured(&white);
    material.base.tint = [0.9, 0.35, 0.25, 1.0];
    let draws = [SurfaceDraw3D {
        mesh: &cube,
        model: Mat4::IDENTITY,
        material: SurfaceMaterial::from(material),
    }];
    let prepared = renderer.prepare(
        gpu,
        target,
        camera,
        Lighting {
            ambient: [0.2; 3],
            lights: &[sun],
            output_color_space: ColorSpace::Srgb,
            ..Lighting::default()
        },
        &draws,
        None,
        PassOptions::default(),
    )?;
    Ok(vec![prepared.commands])
})?;
picture.write_png("cube.png")?;
```

To draw to a window, create a `FrameSurface` with `FrameSurface::for_window` and
call its `render` with the same closure. It returns `None` while the window is
minimized. If the closure fails, that frame isn't shown and the next one works again.
That next one takes longer, so don't use it to skip frames with nothing new. [Windows](windows.md) shows the window loop, and
`cargo run -p quasar-render-3d --example with_2d` draws 3D with a 2D HUD on
top.

Each `prepare` returns command buffers. The order in which you submit
them is the order of the frame. `PassOptions::default()` clears the target, and
`PassOptions::load()` draws over what is there.

Matrices are column-major `Mat4`s in a right-handed, Y-up world, with clip depth
from 0 to 1. The helpers in `quasar-math` produce them.

## The graphics device

`Gpu` holds the wgpu `instance`, `adapter`, `device` and `queue`.
`Gpu::headless()` picks a graphics card. If your program already has a wgpu
device, wrap it with `Gpu::from_parts`. `Gpu::request_with` and
`FrameSurface::for_window_with` take `GpuOptions`, with features for your own shaders
and the size of memory blocks. `surface.set_depth(false)` leaves out the window's depth
texture if you draw your scene into textures of your own.

To test another card or backend, set the environment variables
`WGPU_ADAPTER_NAME` (part of the card's name) and `WGPU_BACKEND` (`vulkan`,
`metal`, `dx12` or `gl`).

### Compiled shaders

Compiling shaders takes much of a first start. On Vulkan, keep the results for the
next one:

```rust
use quasar::frame::Gpu;
use quasar::storage::ProgramPaths;

let gpu = Gpu::headless()?;
gpu.keep_pipelines(&ProgramPaths::of_this_program()?.cache.join("pipelines"))?;
// Now make the renderers.
```

All of Quasar's renderers use the cache then. For pipelines of your own, call
`gpu.create_render_pipeline` and `gpu.create_compute_pipeline` in place of the
device's functions. A thread in the background writes new pipelines to the folder within
ten seconds, and the rest when the last clone of the `Gpu` is dropped. The driver trusts these files, so
use a folder that belongs to the user, never one with downloads. Games that draw with
`RenderGraphPlugin` do all this [by themselves](render-graph.md#device-features-and-memory).

`gpu.save_kept_pipelines` writes at once, for example when loading ends. For a cache that
you hand around yourself, there are `gpu.load_pipeline_cache` and `gpu.save_pipeline_cache`.

A thread that makes textures or pipelines on the side takes a `gpu.clone()`. That is
another handle to the same device, with the same cache.

## Choosing a renderer

| Type | Draws |
|---|---|
| `RenderState3D` | Textured meshes with one directional light |
| `SurfaceRenderState3D` | Many lights and shading models, shadows, normal maps, glow maps, transparency, realistic light |

`SurfaceRenderState3D` is the right choice for most games.

## Meshes

`MeshData` has shapes: `cube`, `cuboid`, `plane`, `sphere`, `cylinder`, `cone`
and `frustum`. `cuboid` takes half sizes, so `cube` is 2 units wide. Join several into one mesh with `transformed` and `append`,
which saves draws. For your own geometry, call `Mesh::upload` with vertices
(position, normal, UV) and triangle indices, or `Mesh::upload_colored` to add a
linear RGBA color per vertex.

## Lights

| Light | Fields |
|---|---|
| `Directional` | `direction` the light travels in, `color`, `intensity` |
| `Point` | `position`, `color`, `intensity`, `range`, `attenuation` |
| `Spot` | As `Point`, plus `direction`, `inner_angle`, `outer_angle` and `cookie` |

Spot angles are half angles in radians: full brightness inside `inner_angle`,
none beyond `outer_angle`. `attenuation` is `Smooth`, `InverseSquare` or
`Curve { exponent }`, and always reaches zero at `range`. A `LightCookie`
projects a pattern such as rings, bars or leaves; use `LightCookie::NONE` for
none.

The renderer sorts lights into screen clusters when a scene has a dozen or
more, so each pixel only computes the lights near it. A renderer can be created
for up to 4096.

### Color spaces

Light is computed in linear color. Set `output_color_space` to `Srgb` when
you draw solid objects straight to the screen. Use `Linear` for a
[`SceneTarget`](#hdr-bloom-and-tone-mapping), and whenever you draw transparent
objects, because blending needs linear values.

## Materials

`LitMaterial::textured(&view)` starts from sensible values. Change `base.tint`,
`specular`, `shininess`, `emissive` and `alpha_cutoff`, and pick a
`ShadingModel`:

- `Unlit`, `Diffuse` and `BlinnPhong` (the default) are the classic models.
- `Toon` draws in bands, adjusted with `set_toon`.
- `Realistic` uses `metallic` and `roughness`. See
  [Realistic light](#realistic-light).

`SurfaceMaterial::from(lit)` adds a `normal_map`, an `emissive_map`, a
`finish_map` (occlusion in red, roughness in green, metal in blue), a `blend`
mode and `receives_shadows`. If normal maps look inside out, set `flip_y`.

Its `shader` is a WGSL [shader of your own](material-shaders.md#without-components).

## Shadows

Draw shadow maps with `ShadowRenderState3D`, then pass them to the renderer:

<!-- sample: use quasar_render_3d::*; let gpu = quasar_frame::Gpu::headless()?; let light_view_projection = quasar_math::Mat4::IDENTITY; let draws: Vec<SurfaceDraw3D> = vec![]; let (target, camera, lighting): (quasar_frame::RenderTarget, LitCamera3D, Lighting) = todo!(); let mut renderer = SurfaceRenderState3D::new(&gpu, 32, 4)?; -->
```rust
let mut shadows = ShadowRenderState3D::new(&gpu, ShadowConfig::default())?;

// Every frame:
let casters: Vec<_> = draws.iter().map(|draw| draw.shadow_caster()).collect();
let maps = shadows.prepare(&gpu, &[ShadowView {
    light_index: 0,
    view_projection: light_view_projection,
    settings: ShadowSettings::default(),
    casters: &casters,
}])?;
let scene = renderer.prepare(
    &gpu, &target, camera, lighting, &draws, Some(&maps.binding()), PassOptions::default(),
)?;
gpu.queue.submit([maps.commands, scene.commands]);
```

`light_index` is the light's position in `Lighting::lights`. For a sun, use an
orthographic matrix around the area you want shadowed. For a spotlight, use a
perspective matrix with a field of view of twice `outer_angle`. Submit the
shadow maps before the pass that reads them.

A light can have several views, such as cascades for a sun or six cube faces for
a point light. List the most detailed view first.

`ShadowConfig` sets the size and number of maps:

| Field | Default | Range |
|---|---|---|
| `resolution` | 1024 | 32 to 4096 |
| `max_maps` | 2 | 1 to 16 |
| `max_casters` | 4096 | |
| `max_depth_bytes` | 64 MiB | |

`ShadowSettings` controls the look of each view. Raise `bias` (0.001) or
`normal_bias` (0.015) if surfaces shadow themselves in stripes, and lower them
if shadows separate from their objects. `filter` goes from `Hard` over `Pcf3`
(the default) and `Pcf5` to `Smooth`.

### Shadows of many lights

`ShadowAtlas` puts the maps of many lights into one texture, each as large as that
light deserves. It keeps a map until its light or something in it moves. This one has a
spotlight with a map 1024 pixels wide and a lamp whose six maps can be smaller:

<!-- sample: use quasar_render_3d::*; let gpu = quasar_frame::Gpu::headless()?; let views = [quasar_math::Mat4::IDENTITY; 7]; let casters: Vec<ShadowCaster> = vec![]; -->
```rust
let mut atlas = ShadowAtlas::new(&gpu, AtlasConfig::default())?;

// Every frame. The most important light comes first.
let wanted = [
    AtlasRequest { maps: 1, size: 1024, least: 256 },
    AtlasRequest { maps: 6, size: 512, least: 128 },
];
let sizes = atlas.config().fit(&wanted); // Less if there isn't room, 0 for none.
let light_of = |view: usize| usize::from(view > 0);
let maps: Vec<_> = (views.iter().enumerate())
    .filter(|(i, _)| sizes[light_of(*i)] > 0)
    .map(|(i, view)| AtlasMap {
        light_index: light_of(i),
        view_projection: *view,
        settings: ShadowSettings::default(),
        size: sizes[light_of(i)],
        reach: None,
        others: Some(0),
    })
    .collect();
let shadows = atlas.prepare(&gpu, &maps, &casters)?;
```

Give `shadows.binding()` to the renderer and submit `shadows.commands` first, as
above. To keep maps that show the same, the atlas compares the meshes, places
and textures of the casters. When you change what is inside a mesh or a texture, change the
caster's `revision` too.

To draw things of your own into the maps, set `others` to a number that changes
whenever they do, and draw them into each of `shadows.drawn`, the maps that
are drawn again. A map is only a part of the texture, so begin the pass with
`map.depth.pass(&mut encoder, "my shadows")`. With `others: None`, a map is drawn
again every time. `reach` is the center and radius of what the light can reach, which
saves time when there are many lights.

## Transparency

Give transparent objects to `prepare_transparent` after the solid ones. It sorts
them from far to near. The blend modes are `Alpha`, `Additive` and
`Premultiplied`. Draw into a linear target.

Turn `depth_write` off in their material, or they hide what is behind them if they
cross. Give closed meshes the face policy `SingleSided`, so that their far side doesn't
show through the near one.

### Glass

`LitMaterial::let_through` makes a realistic material glass. It shows a `SceneCopy`, a
copy of what is drawn so far with smaller levels for the blur:

<!-- sample: use quasar_render_3d::*; let gpu = quasar_frame::Gpu::headless()?; let scene: SceneTarget = todo!(); let mut renderer: SurfaceRenderState3D = todo!(); let view_projection = quasar_math::Mat4::IDENTITY; -->
```rust
let mut copy = SceneCopy::new(&gpu)?;

// Every frame, after the solid things:
gpu.queue.submit([copy.take(&gpu, &scene.target(), &view_projection)?]);
renderer.set_behind(copy.picture());
// Now draw the glass, from far to near.
```

Glass shows other glass only if that was drawn before the copy. Take another one in between
where they overlap. After `set_behind(None)`, glass is blended with what is
behind it, without bending and blur.

## HDR, bloom and tone mapping

Draw the scene into a `SceneTarget`, which stores brightness above 1, and let a
`PostChain` bring it to the screen:

<!-- sample: use quasar_render_3d::*; let gpu = quasar_frame::Gpu::headless()?; let target: quasar_frame::RenderTarget = todo!(); -->
```rust
let scene = SceneTarget::new(&gpu, 1280, 720)?;
let mut post = PostChain::new(&gpu)?;

// Every frame, draw into `scene.target()` with `ColorSpace::Linear`. Then:
let settings = PostSettings {
    exposure: 1.2,
    tonemap: Tonemap::Aces,
    ..PostSettings::default()
};
let commands = post.prepare_scene(&gpu, &scene, &target, &settings)?;
```

`PostSettings` also has `bloom`, `vignette`, `grade` and `smooth_edges`. Resize
the scene target with the window. `SceneLook` stores fog, light and color
settings together and blends between two sets with `lerp`, for example when a
player enters a cave.

## Frames that add up, and other sizes

`Temporal` adds up frames that are each drawn a fraction of a pixel off, for
calm edges on wires and leaves. The scene may be smaller than the output, which
then still gets most of the details:

<!-- sample: use quasar_render_3d::*; let gpu = quasar_frame::Gpu::headless()?; let output: quasar_frame::RenderTarget = todo!(); let view_projection = quasar_math::Mat4::IDENTITY; -->
```rust
let scene = SceneTarget::new(&gpu, 960, 540)?;
let mut temporal = Temporal::new(&gpu)?;

// Every frame, draw into `scene.target()` with this view:
let drawn_with = temporal.view(view_projection, (960, 540), (1920, 1080));
// Then add the frame to the last ones:
let commands = temporal.prepare(&gpu, &TemporalFrame {
    scene: scene.target(),
    view_projection,
    moved: &[],
    light: true,
    output: &output,
})?;
```

The camera is taken care of. List meshes that move by themselves in `moved`,
with their matrix of the last frame; for a `SkinnedCrowd`, `keep_before` and
`before` give the last pose. Set `light` to `false` for a scene that is already
in display colors. After a cut to another place, call `forget`.

`Rescaler` only enlarges or shrinks a picture, without other frames.

## Fog and effects

`set_fog` on a renderer fogs everything it draws:

<!-- sample: use quasar_render_3d::*; let gpu = quasar_frame::Gpu::headless()?; let mut renderer = SurfaceRenderState3D::new(&gpu, 32, 4)?; -->
```rust
renderer.set_fog(Some(
    Fog::distance([0.6, 0.7, 0.8], 20.0, 120.0)
        .with_height(HeightFog { base: 0.0, density: 0.05, falloff: 0.3 }),
))?;
```

`with_scattering` makes lights glow in the fog. More effects have a type each:

| Type | Effect |
|---|---|
| `VolumetricFog` | Fog with visible light beams |
| `ScreenEffects` | Ink outlines on edges, and sun rays |
| `OutlineRenderer` | Outlines around chosen meshes, also behind walls |
| `DecalRenderer` | Images projected onto surfaces: bullet marks, dirt, blob shadows |
| `ParticleSystem` | [GPU particles](particles.md) |

Run them after the solid objects, on the same `SceneTarget`. A decal is a
unit box that projects its image along its local Y axis; place it so that the
box crosses the surface.

## Loading models

The `model-assets` feature uploads models that
[`quasar-assets`](asset-management.md) loaded. Turn on the `gltf` feature of
`quasar-assets` too:

<!-- sample: use quasar::assets::*; use quasar_render_3d::*; let gpu = quasar_frame::Gpu::headless()?; let mut renderer = SurfaceRenderState3D::new(&gpu, 32, 4)?; let place = quasar_math::Mat4::IDENTITY; -->
```rust
let mut assets = AssetServer::default();
assets.mount_file("", "assets")?;
assets.register(GltfLoader::lenient());
let model = assets.load::<GltfLoader>("models/crate.glb")?;

let uploaded = UploadedModel::upload(&gpu, &model, ModelUploadOptions {
    material_conversion: MaterialConversion::Realistic,
    ..ModelUploadOptions::default()
})?;
uploaded.bind_samplers(&gpu, &mut renderer)?;

// Every frame:
let draws = uploaded.draws(place);
```

`draws` go into `SurfaceRenderState3D::prepare`. `bounds()` returns the size of
the model. When models have cut-out materials, also call `bind_shadow_samplers`
with the shadow renderer. If you call `clear_bindings` on a renderer, bind the
samplers again.

Pick a loader for how strict it should be:

| Loader | Accepts |
|---|---|
| `GltfLoader::default()` | Models without skeletons. Reports an error for anything unsupported |
| `GltfLoader::animated()` | Skeletons and clips too |
| `GltfLoader::lenient()` | Everything it can use. Leaves out the rest and lists it in `warnings` |
| `GltfLoader::clips()` | Only nodes and clips, also from files without shapes |

With `shapes_optional`, a loader for models also takes a file that has clips and no mesh.

#### Extensions of glTF

| Extension | |
|---|---|
| `KHR_materials_unlit`, `KHR_materials_emissive_strength` | Read |
| `KHR_materials_transmission`, `KHR_materials_ior` | Read, without a picture for the transmission, and from an index of 1 |
| `KHR_texture_transform` | Read, if all textures of a material are placed the same way |
| `KHR_materials_volume` | Thickness without a picture. The color that light gets inside is a tint of the whole surface |
| All others | Not read |

A file can use any extension; what isn't read is left out. `model.left_out()` lists it, with
the materials it belongs to, and so do `quasar-cook --notes` and the console of a game. But a
file can also *require* an extension, and then it only loads if everything it uses of
it is read. That is why a file can't require `KHR_materials_volume`.

And a material conversion for the look you want:

| `MaterialConversion` | Result |
|---|---|
| `RejectPbr` (default) | An error for models with metal and roughness |
| `ClassicApproximation` | Converts them to `BlinnPhong` |
| `Realistic` | Keeps them, for `ShadingModel::Realistic` |

### Simpler versions far away

With the `levels` feature of `quasar-assets`, `add_levels` makes simpler versions of each
part before you upload the model. Each has half the triangles of the one before and knows
how far its shape is off. `pick_level` finds the simplest one that nobody can tell from
the whole part:

<!-- sample: use quasar::assets::model::*; use quasar_render_3d::*; use quasar_math::*; let gpu = quasar_frame::Gpu::headless()?; let mut model = Model3D::default(); let (view_projection, eye, place) = (Mat4::IDENTITY, Vec3::ZERO, Mat4::IDENTITY); -->
```rust
model.add_levels(&LevelOptions::default());
let uploaded = UploadedModel::upload(&gpu, &model, ModelUploadOptions::default())?;
let mut last = vec![0; uploaded.instances().len()];

// Every frame, with the height of the picture in pixels:
let picture = PictureScale::new(view_projection, eye, 1080);
let mut draws = uploaded.draws(place);
for ((draw, part), last) in draws.iter_mut().zip(uploaded.instances()).zip(&mut last) {
    let pixels = picture.pixels_of(draw.mesh, &draw.model);
    // One pixel off is fine.
    *last = pick_level(uploaded.level_errors(part.primitive), pixels, 1.0, *last);
    if let Some(simpler) = uploaded.level(part.primitive, *last) {
        draw.mesh = simpler;
    }
}
```

`last` keeps parts from changing back and forth while the camera trembles. For a
`SkinnedMesh`, `Mesh::with_triangles_of` puts the triangles of a level on the points that
the bones have moved.

## Animated characters

`SkinnedMesh` holds a mesh with joints. Compute a pose with
[`quasar-animation`](animation.md), give the joint matrices to
`SkinningPass::prepare` and submit its commands before the draws. The skinned
mesh then draws like any other. To use an encoder of your own, call `record` for
each mesh and `finish` once after the last. For many characters that share a mesh, use
`SkinnedCrowd` with `prepare_crowds`. A skeleton can have 1024 joints.

## Realistic light

With `ShadingModel::Realistic` and an HDR target, these add what the
[`Lighting3d` component](realistic-lighting.md) does:

| Type | Adds |
|---|---|
| `SurroundingsRenderer` | Ambient light and reflections from a sky or a cube picture of a room |
| `AmbientOcclusion` | Darker corners and contact points |
| `BouncedLightRenderer` | Light reflected between surfaces |
| `ScreenReflections` | Reflections of what is on the screen |

Set `decode_colors: true` in `Lighting`, so that sRGB material colors become
linear, and pass the results in `Lighting::indirect` as an `IndirectLight`.

`BouncedLightRenderer::update` does a little work each frame for the points of a
`BounceGrid`, and none while nothing changes. `wider` puts up to three larger grids
around the first. In a large scene, leave out what makes no difference with
`grid.minds(&thing)`:

<!-- sample: use quasar_render_3d::*; use quasar_math::Vec3; let gpu = quasar_frame::Gpu::headless()?; let mut bounced = BouncedLightRenderer::new(&gpu)?; let eye = Vec3::ZERO; let mut things: Vec<BounceThing> = Vec::new(); let around = SurroundingsRenderer::new(&gpu, 0)?; let sky = IndirectLight { surroundings: around.surroundings().clone(), sky: 1.0, reflections: 1.0, bounced: None, rooms: Vec::new(), screen: None, ambient_alpha: false }; let lighting = Lighting { indirect: Some(&sky), ..Default::default() }; -->
```rust
let grid = BounceGrid { middle: eye, spacing: 2.0, dims: [24, 10, 24], wider: 2 };
things.retain(|thing| grid.minds(thing));
let scene = BounceScene { things: &things, lighting, around_changed: false, points: 1536 };
if let Some(work) = bounced.update(&gpu, &grid, &scene)? {
    gpu.queue.submit([work]);
}
let light = bounced.binding(1.0); // for IndirectLight::bounced
```

## Drawing many objects

Turn on instancing to merge draws that share a mesh and textures, and frustum
culling to skip what the camera can't see:

<!-- sample: use quasar_render_3d::*; let gpu = quasar_frame::Gpu::headless()?; -->
```rust
let mut renderer = SurfaceRenderState3D::with_submission(&gpu, 32, 4, SubmissionConfig {
    instancing: true,
    frustum_culling: true,
    max_instances: 4096,
})?;
```

Culling needs the `visibility` feature. Only draws next to each other in the
list are merged, so sort them by mesh and material. `max_instances` can be up to
65,536, and `work_stats()` reports how many objects were culled and drawn.

### Things that stay on the graphics card

What rests doesn't have to be sent again for every picture. Put it into a `MeshScene`:

<!-- sample: use quasar_render_3d::*; use quasar_math::Mat4; let gpu = quasar_frame::Gpu::headless()?; let cube = MeshData::cube().upload(&gpu)?; let (_texture, white) = quasar_frame::rgba8_texture(&gpu, "white", 1, 1, &[255; 4])?; let mut renderer = SurfaceRenderState3D::new(&gpu, 32, 0)?; let target = quasar_frame::OffscreenTarget::new(&gpu, 64, 64)?; let camera = LitCamera3D { view_projection: Mat4::IDENTITY, position: [0.0; 3] }; -->
```rust
let mut scene = MeshScene::new(&gpu, PropCull::Auto)?;
let rock = scene.insert(&SceneMesh {
    mesh: cube.clone(),
    levels: Vec::new(),
    model: Mat4::IDENTITY,
    material: LitMaterial::textured(&white).into(),
    casts_shadows: true,
    closed: true,
})?;
scene.set_model(rock, Mat4::from_rotation_y(1.0));

// In every frame:
let options = ScenePass { leave_out_hidden: true, ..ScenePass::default() };
let prepared = renderer.prepare_scene(
    &gpu, &target.target, camera, Lighting::default(), &mut scene, None, &options,
)?;
gpu.queue.submit([prepared.commands]);
```

- The graphics card finds out what the camera sees and which of the `levels` each thing
  needs. The CPU's work doesn't grow with the number of things, only with the changes.
- `leave_out_hidden` skips what is behind other things. It costs two passes more, so use it
  for scenes where much is hidden.
- `shadows` draws the scene into shadow maps. `stamp` returns the number that
  [`AtlasMap::others`](#shadows-of-many-lights) asks for, so that a map is only drawn again if something in
  it changed.
- It takes solid things only. Draw what is see-through, has bones or moves in every frame with
  `prepare`.
- `shown` says how many things and triangles were drawn a few frames ago.

For thousands of plants, stones or props with one simple shading, use `PropRenderer`. It keeps instances
in a `PropSet` on the GPU, culls them there and picks from up to four
levels of detail. `PropShading::output_color_space` works as described under
[Color spaces](#color-spaces).

Every renderer here can draw for several cameras in one frame, into pictures of different sizes: call
it once for each. [Several cameras in one frame](voxel-rendering.md#several-cameras-in-one-frame)
says what each camera needs of its own.

Terrain, foliage, sky, rain and water have renderers here as well; see
[Outdoor worlds](outdoor-worlds.md).

## Picking

`LitCamera3D` converts between the screen and the world: `project` finds
where a point appears, `unproject` goes back, and `pick_ray` returns the ray
under the mouse. Test the ray with [`quasar-spatial`](spatial.md) or
[physics](physics.md).

## Your own shaders

`with_fragment_shader` on a renderer replaces its fragment shader with WGSL.
Start from `DEFAULT_SURFACE_FRAGMENT_SHADER`, which shows the bindings and inputs,
and keep the entry point `main`.

For complete control over vertices and pipelines, `RecordRenderer` draws your
own programs with a small record of data per instance: beams, debug lines,
grass, a vertex format from an existing game. You write a record as bytes and
read it in the vertex shader. Programs can be WGSL, GLSL (feature `glsl`) or
SPIR-V (feature `spirv`), and `warm_up_all` compiles pipelines before they are first
needed. The [API docs of `records`](https://github.com/HungLo2020/Quasar/blob/main/crates/quasar-render-3d/src/records.rs)
have an example.

Your programs can read textures, samplers and buffers of your own from group 1 on.
List them as `ProgramBindings` and give the list to the draw:

<!-- sample:
let (program, batch): (quasar::render_3d::RecordProgramId, &quasar::render_3d::RecordBatch) = todo!();
let (noise, lights): (&quasar::gal::TextureView, &quasar::gal::Buffer) = todo!();
let seconds = 1.0f32; -->
```rust
use quasar::render_3d::{PassSampler, ProgramBindings, RecordDraw};

let bindings = ProgramBindings::new()
    .texture(1, 0, noise)
    .sampler(1, 1, PassSampler::LINEAR)
    .buffer(1, 2, lights.slice(..))
    .block(1, 3, &seconds.to_ne_bytes());
let draw = RecordDraw {
    bindings: Some(&bindings),
    ..RecordDraw::new(program, batch)
};
```
The numbers are the `@group` and `@binding` in the shader. The renderer reads the rest
from the shader: what each number is, which stage uses it, and whether the format of
your texture can be filtered. You can make the list anew every frame. While the same
textures and buffers are in it, no bind groups or pipelines are made
(`RecordStats::bind_groups_created` stays 0). A list that you keep is faster still: with
hundreds of different ones in a frame, make each once and change only its blocks, with
`set_block`.

`block` is for small uniform blocks that change often. The renderer keeps their buffer, and
every draw sees its own bytes. The list may hold more than a program uses, so several
programs can share one. If something is missing or of the wrong kind, the error names it as
the shader does.

To compile a pipeline while its textures are still loading, say what will be there. A
draw needs the real thing:

<!-- sample:
let (program, formats): (quasar::render_3d::RecordProgramId, quasar::render_3d::PassFormats) = todo!(); -->
```rust
use quasar::gal::{SamplerBindingType, TextureFormat};
use quasar::render_3d::{BindingKind, PipelineRequest, ProgramBindings};

let request = PipelineRequest {
    bindings: ProgramBindings::new()
        .placeholder(1, 0, BindingKind::Texture(TextureFormat::Rgba8UnormSrgb))
        .placeholder(1, 1, BindingKind::Sampler(SamplerBindingType::Filtering))
        .placeholder(1, 2, BindingKind::Buffer)
        .placeholder(1, 3, BindingKind::MovingUniform), // a `block`
    ..PipelineRequest::new(program, formats)
};
```

Give the requests to `warm_up_all`. The same pipeline serves nearest and linear samplers, unless
a texture can't be filtered.

If you make bind groups yourself, put them in `RecordDraw::bind_groups`. The `bindings`
then have the groups after them.

Command buffers from raw wgpu work in the same frame, since `Gpu` exposes the
`device` and `queue`. For full-screen passes, use
[`GamePasses` or a shader pack](render-graph.md).

### Models of your own

`ModelBuffer` keeps many models of one vertex format in one vertex and one index buffer.
Drawing different ones then needs no change of buffers:

<!-- sample:
let (gpu, program, batch): (&quasar::frame::Gpu, quasar::render_3d::RecordProgramId, &quasar::render_3d::RecordBatch) = todo!();
let (vertices, indices): (Vec<u8>, Vec<u32>) = todo!(); -->
```rust
use quasar::render_3d::{ModelBuffer, RecordDraw};

let mut models = ModelBuffer::new(gpu, 12)?; // 12 bytes a vertex
let rock = models.add(gpu, &vertices, &indices)?;

// The rock, for the first 50 records of the batch.
let ranges = [rock.instances(0..50)];
let draw = RecordDraw::models(program, batch, models.draws(&ranges));
```

The program is made with `RecordVertices::Model`. It reads the vertices through a
`VertexLayout`, or from `models.vertex_buffer()` as a storage buffer. For models that are
only vertices, use `ModelBuffer::without_indices` and give `add` an empty list of indices.

The buffers are replaced by larger ones when they are full. If you made a bind group with
them, make it again when `models.generation()` has changed.

If your game makes models on one thread and draws on another, as with a
[`SubmitThread`](render-graph.md#rendering-on-another-thread), split the buffer:

<!-- sample:
let gpu: &quasar::frame::Gpu = todo!();
let (vertices, indices): (Vec<u8>, Vec<u32>) = todo!();
let models: quasar::render_3d::ModelBuffer = todo!(); -->
```rust
let (mut placer, mut placed) = models.split();

// On the game's thread. No graphics card is needed here.
let tree = placer.add(vertices, &indices)?;
let ranges = vec![tree.instances(0..1)];
let changes = placer.changes(); // send it with the frame's ranges

// On the thread that draws, before the frame is drawn:
placed.apply(gpu, changes)?;
let models = placed.draws(&ranges);
```

`apply` uploads the models that were added up to that frame, and no later ones. So the game
can remove a model as soon as its next frame doesn't show it. The frames that are still
on their way draw it as before, even if another model gets its room. Draw the frames in
the order they were made. If one is dropped, its models are uploaded with the next one.

If the game's thread has no `Gpu` at all, begin with `ModelPlacer::new(12)?` or
`ModelPlacer::without_indices(12)?`. They return the same two halves, and the first `apply` makes
the buffers. Each can grow to 256 MiB, which every device supports.

### Many batches in a frame

`RecordBatch::write` compares the records with the last ones and uploads only the parts that
changed. So keep each record at its place from frame to frame: one that moves in the list
changes everything after it.

Each `write` and `set_uniform` that changes something is an upload of its own. A frame with many batches is cheaper when they share one:

<!-- sample:
let (gpu, encoder): (&quasar::frame::Gpu, &mut quasar::gal::CommandEncoder) = todo!();
let mut batches: Vec<(quasar::render_3d::RecordBatch, Vec<u8>)> = todo!(); -->
```rust
use quasar::frame::StagingBatch;

let mut uploads = StagingBatch::new(gpu);
for (batch, records) in &mut batches {
    batch.stage(gpu, &mut uploads, records)?; // `stage_uniform` for the uniform block
}
uploads.encode(encoder); // before the passes that draw them
```

The new records are there from that place in the encoder on. Don't use `write` for the same
batch in the same frame, because it always goes first. If the frame fails and you drop its
commands, the next frame uploads the records again.

For data that is not in a batch, such as a storage buffer of your own,
[`DiffBuffer`](render-graph.md#buffers-that-change-a-little) does the same.

A camera that all batches read belongs in one `block` of a `ProgramBindings` list that all
the draws share. It is then uploaded once for each call of `draw` or `encode`, not once for
each batch.

## Features

| Feature | Adds |
|---|---|
| `native` (default) | The backends `vulkan`, `metal`, `dx12` and `gles`. Each is also a feature |
| `model-assets` | `UploadedModel` |
| `visibility` | Frustum culling |
| `terrain` | Terrain rendering |
| `glsl`, `spirv` | Shaders in those formats |
| `config` | Read `SubmissionConfig` from [configuration](configuration.md) |
| `diagnostics` | Trace spans for [diagnostics](diagnostics.md) |

[Nightwatch](https://github.com/HungLo2020/Quasar/tree/main/examples/nightwatch)
uses most of this page in one game.
