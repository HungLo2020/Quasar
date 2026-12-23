# Frame composer and standard renderer

`quasar-render-graph` draws one frame on one GPU device from ordered
*features* supplied by any renderer: a `quasar-render-3d` world pass, a
voxel terrain pass, a `quasar-render-2d` HUD, or a raw wgpu pass. Every
feature reads one *snapshot* of the frame's data and never the live game
state, so the simulation can run the next tick while the GPU work for this
one is recorded.

It is optional. Games that call `quasar-render-2d`/`3d` directly keep
working; the composer only orders what they already do.

## Pieces

| Type | What it does |
|---|---|
| `RenderSnapshot<'a>` | Per-frame values keyed by type. Values are owned (`insert`, must be `Send + Sync`) or borrowed (`borrow`, inline frames only). |
| `OwnedSnapshot` | A snapshot with only owned values; it can be sent to the submit thread. `view()` gives a `RenderSnapshot`. |
| `RenderFeature` | `name`, `prepare(&FeatureContext) -> FeatureOutput` (command buffers plus draw and upload counts), `resize`, `release`. |
| `RawPass` | A feature from a closure, for one-off wgpu passes. |
| `Composer` | Features in `(order, insertion)` order. `compose` returns the command buffers in that order; `last_report` names each feature with its buffer count, CPU time and stats, and has the [GPU time of each step](profiling.md#gpu-time-of-each-step). Features can be enabled, disabled and reordered by name, and found by type with `feature::<T>()`. |
| `SubmitThread` | A thread that owns the `Gpu`, the composer and the output (offscreen target or window surface) and does every GPU call. One frame waits while another is recorded, so the simulation is at most one frame ahead. `spawn` builds the composer on the thread, so features need not be `Send` (text engines behind `Rc` are fine). `edit` runs a closure on the composer between frames. |

## Runtime integration (`runtime` feature)

`RenderGraphPlugin` adds `Extracted`, `RenderRequests` and `LastFrame`.
Systems in the `Extract` schedule insert values into `ResMut<Extracted>`;
`render_frame` in `Render` takes the snapshot and composes it, inline or on
the submit thread, through the non-send `Renderer` resource. `RenderDevice`
gives any system the wgpu device and queue for creating GPU resources.

```rust
app.add_plugins(RenderGraphPlugin).add_systems(Extract, extract_world);
let renderer = Renderer::threaded(SubmitThread::spawn(gpu, Output::Offscreen(target), |gpu| {
    let mut composer = Composer::new();
    composer.add(0, WorldFeature::new(gpu)?).add(100, HudFeature::new(gpu)?);
    Ok(composer)
})?);
app.world_mut().insert_non_send(renderer);
```

## Standard renderer

`StandardRenderPlugin` of
[`quasar-render-standard`](https://github.com/HungLo2020/Quasar/blob/main/crates/quasar-render-standard/README.md)
draws the scene components of `quasar-components` with no game code:

| Component | Draws |
|---|---|
| `Camera` | the view: `Projection::Perspective { fov_y, near, far }` or `Orthographic { height, near, far }`, a clear colour and the `ambient` light; the active camera with the lowest `order` wins |
| `Mesh` | `shape`: `Cube`, `Sphere`, `Cylinder`, `Plane`, `Quad` or `Model("models/ship.glb")` (glTF under the asset root, with or without a skeleton); `color`, optional `texture` (PNG), `emissive`, `unlit`, `shadows` |
| `Animation` | plays a clip of the entity's model or sprite sheet |
| `Sprite` | a picture ([formats](components.md#picture-and-sound-formats)) or a frame of a [sprite sheet](components.md#sprite-sheets) on a card of `size`, with `tint`, `layer` and flips |
| `Material`, `Lighting3d`, `BouncedLight`, `ReflectionProbe` | [what meshes are made of, and light as in the real world](realistic-lighting.md) |
| `TileMap` | a [tile map](components.md#tile-maps), its layers among the sprites, and its liquids in front of them |
| `Lighting2d`, `Light2d`, `BlocksLight` | [light and darkness in 2D](tile-worlds.md#light-and-darkness) |
| `VoxelWorld` | a [block world](block-worlds.md), with `VoxelOutline`s (feature `voxel`) |
| `Terrain`, `Foliage`, `Sky`, `Weather`, `Water` | [landscapes, plants, the sky, rain and seas](outdoor-worlds.md) |
| `ShaderPack` | the finished picture through a [shader pack](#shader-packs-data-defined-pipelines) |
| `Particles` | [smoke, sparks, magic](components.md#particles) |
| `Look` | [fog, bloom and colours](components.md#fog-bloom-and-colors), for the scene or a part of it |
| `Light` | `Directional`, `Point` or `Spot`, with `color`, `intensity`, `range` and `angle`; casts `shadows`. A frame uses up to 32: suns first, then the nearest |
| `Text` | a line of text in the world, at `size` and `color` |
| `UiPanel`, `UiButton`... | the [on-screen UI](components.md#on-screen-ui), in front of everything |

A scene without lights or a `Sky` gets a default sun; without a camera, a default
view. Things that move in ticks are drawn [smoothly in between](components.md#smooth-movement).
Transparent draws are sorted back to front. Textures and
models load from the `AssetRoot` resource: [the files of the game](asset-management.md). Problems (a
missing file) are printed once, and listed by `Composer::problems` until they are gone.

Feature `window` of `quasar-render-graph` presents the composed frame to the game's window
(`quasar-runtime`'s `PrimaryWindow`), resizing with it and releasing the
GPU on suspend. The umbrella crate's `render` feature turns both on. Landscapes, sky,
water, tile maps, particles, 2D light and blocks are drawn with
[features of their own](components.md):

```rust
app.insert_resource(AssetRoot::folder("assets"))
    .add_plugins(StandardRenderPlugin::default());
quasar::runtime::run_windowed(app, quasar::app::AppConfig::for_window(window));
```

The template game does this in `game/src/render.rs`. `render_standard::screenshot(&mut
app, (960, 540))` draws the app's current state without a window.
[Game components](components.md) shows how to use all of these.

### A game's own drawing

The standard renderer draws every frame in the same named steps:

| `Step` | What happens |
|---|---|
| `Prepare` | load, upload, pose; nothing is drawn yet |
| `Shadows` | the shadow maps |
| `Reflections` | what is solid and the sky, into a small picture for a `ReflectionProbe`; only while one is taken |
| `Solid` | everything solid |
| `AfterSolid` | over what is solid, using its depth: fog, marks on surfaces |
| `SeeThrough` | glass, water, sprites, text and particles, far to near across everything that draws |
| `AfterSeeThrough` | rain and snow, outlines |
| `Post` | the finished picture: exposure, bloom, a colour look |

The [UI](components.md#on-screen-ui) comes after them. What draws in these steps are
`StandardPart`s. Quasar's own are `ambient occlusion` (order -50, in scenes with `Lighting3d`), `sky` (-40), `terrain` (-30), `foliage` (-25), `voxels` (-20), `tile maps` (-10), `objects` (0:
meshes, models and text), `sprites` (1), `particles` (10), `weather` (20), `water` (30), `lights 2d` (50), `shader pack`
and `looks` (100: fog, bloom and colours). A game or a plugin adds its own to the `StandardParts` resource:

```rust
use quasar::render_standard::{StandardPart, StandardParts, Step, StepContext};

impl StandardPart for Sky {
    fn name(&self) -> &str {
        "sky"
    }
    fn draw(&mut self, step: Step, ctx: &mut StepContext<'_>) -> GraphicsResult<()> {
        if step == Step::AfterSolid {
            let commands = self.record(ctx.gpu, ctx.target, ctx.view)?;
            ctx.submit(commands);
        }
        Ok(())
    }
}

StandardParts::of(app.world_mut()).add(10, "sky", |gpu| Ok(Box::new(Sky::new(gpu)?)));
```

- Every part gets the same camera (`ctx.view`), lights, shadow maps, and
  colour and depth target, so parts hide, light and shade each other. Draw
  over what is in the target; it is cleared before `Solid`.
- `shadow_casters` gives Quasar meshes to cast shadows with. A part with
  geometry of its own kind returns `true` from `casts_shadows` and draws
  into `ctx.shadow_maps` itself.
- `see_through` lists see-through things with their distance, and
  `draw_see_through` draws the ones it is asked for. That way a game's
  water and Quasar's sprites end up in the right order.
- `ctx.look()` is the [`Look`](components.md#fog-bloom-and-colors) at the camera,
  and `ctx.fog()` its fog: give it to what the part draws, so that it
  disappears in the distance like everything else.
- `ctx.realistic()` is the scene's [`Lighting3d`](realistic-lighting.md), if it has one. The target then holds light:
  `ctx.lighting()` tells the passes of `quasar-render-3d`, and `ctx.light(color)` converts a color for your own shaders.
  `sky` returns the sky a part draws, so that it lights such a scene and mirrors in it. `bounces` returns the solid
  things that light bounces off, when `ctx.bounces()` asked for them in `Prepare`.
- `Step::Reflections` draws what is solid and the sky into a small picture for a `ReflectionProbe`. A part that doesn't
  handle it is not mirrored there. It runs before `Solid`, with a view and target of its own.
- `scene_target` has the frame drawn into a target of the part's own, such
  as an HDR one, which it then draws to `ctx.output` in `Post`.
- Adding a part under a name that is taken replaces that part, also
  Quasar's. `set_enabled` turns one off, and `remove` takes it out. All of
  this can change while the game runs, and the editor's viewport follows.

[`own_step.rs`](https://github.com/HungLo2020/Quasar/blob/main/crates/quasar-render-standard/examples/own_step.rs)
puts a shader of its own in the place of `looks` and turns the scene into a
comic, in some 40 lines:

```sh
cargo run -p quasar-render-standard --example own_step -- comic.png
```

To draw after the whole frame instead, add features to the composer with
`StandardRenderPlugin::with_features`.

## Shader packs (data-defined pipelines)

`quasar_render_graph::pipeline` loads a pipeline from JSON plus WGSL files,
so a game can change its look, or load a player's shader pack, without
forking a renderer:

```json
{
  "format": 1, "name": "dusk",
  "targets": [{ "name": "lit", "format": "rgba16float", "scale": 1.0 },
              { "name": "bloom", "format": "rgba16float", "scale": 0.5 }],
  "buffers": [{ "name": "look", "values": [0.55, 0.42, 0.62, 0.005] }],
  "passes": [
    { "name": "composite", "inputs": ["scene", "depth"], "buffers": ["look"], "output": "lit", "shader": { "path": "composite.wgsl" } },
    { "name": "blur", "inputs": ["lit"], "output": "bloom", "shader": { "path": "blur.wgsl" } },
    { "name": "final", "inputs": ["lit", "bloom"], "output": "output", "shader": { "path": "final.wgsl" } }
  ]
}
```

- The game draws into `DataPipeline::scene_target` (colour plus a
  sampleable `Depth32Float`); `run` executes the passes in order and the
  last writes the frame (`output`). Targets are `rgba8unorm`, `rgba16float`
  or `r32float`, scaled from the frame size.
- Each pass is a full-screen fragment shader `fs(in: QuasarVertex)`. Quasar
  declares its inputs by name (`scene`, `depth` as `texture_depth_2d`, or an
  earlier target), its buffers (`look.v[0]`, `vec4` arrays), the sampler
  `quasar_sampler`, the per-frame `quasar` uniform (`PostInputs`: resolution,
  time, frame, inverse view-projection, camera, sun) and
  `quasar_world(uv, depth)`.
- `validate` rejects unknown names, reads of later targets, and pipelines
  whose last pass does not write `output`; shader errors are returned, not
  panics. `set_buffer` changes parameters at run time.
- With the composer, `Composer::set_post(Some(Box::new(pipeline)))` draws
  every feature into the scene target and runs the pipeline last; snapshot a
  `PostInputs` to feed it.
- `"shadow": { "size": 2048, "extent": 64.0, "depth": 192.0 }` gives the
  pipeline a sun shadow map: an orthographic `Depth32Float` map centred on
  the camera along `PostInputs::sun_direction`, snapped to whole texels so
  it does not shimmer. After setting `post_inputs`, the game calls
  `shadow_map(gpu)` and draws its casters into `view` with the returned
  world `view_projection` (Quasar's voxel renderer: `prepare_depth`).
  Passes list `shadow` as an input and call
  `quasar_shadow(position, bias)` (3x3 PCF, camera-relative positions
  from `quasar_world`).
- `"gbuffers": [{ "name": "normal", "format": "rgba16float" }]` adds scene
  attachments the renderer writes beside colour; passes read them by name.
  `gbuffer(name)` returns the view to write. The voxel renderer writes the
  `normal` convention (world normal in `rgb`, 1 in `a` on geometry) when
  `VoxelPassOptions::gbuffer` is set. Composer features see only colour and
  depth, so G-buffers are for renderers that know the pipeline.

Full shader packs (the kind players install) need more than a chain of
full-screen passes, so a pipeline file can also use:

- **Several outputs per pass** (`"outputs": ["albedo", "data"]`): the
  fragment returns a struct with one `@location(i)` per output.
- **Target options**: a fixed `"size": [w, h]` instead of `scale`,
  `"clear_color"` or `"keep": true` (keep the contents between passes and
  frames; not together with `ping_pong`), `"mipmaps": true` (the chain is rebuilt after each write) and
  `"ping_pong": true` (two copies: a pass reads the latest and writes the
  other, and the engine flips them, for temporal accumulation).
- **Compute passes** (`"compute": { "workgroup": [8, 8] }`): `cs` writes
  its outputs as storage textures; by default one invocation per texel.
- **Images** (`"images": [{ "name": "noise", "path": "noise.png" }]`)
  loaded from the pack and read by name. Packs load from a directory or
  any `PackFiles` source (`DataPipeline::with_files`).
- **Options and conditions**: `"options"` are switches or numbers the
  player changes with `set_option`; shaders see each as a WGSL constant,
  and a pass with `"condition": "bloom"` (or `"!bloom"`,
  `"quality >= 2"`) runs only while it holds.
- **Geometry programs** (`"programs"`): the pack's own shader for each kind
  of scene draw (`terrain_solid`, `terrain_cutout`, `terrain_translucent`,
  `entities`, `hand`, `sky`, `weather`, `shadow`), with the G-buffers it
  writes. `geometry_program(kind)` returns the WGSL and attachments;
  `VoxelPassOptions::programs` and `LitRenderState3D::set_program_outputs`
  (with `with_fragment_shader`) draw with them, so G-buffer contents are
  defined by the pack. The voxel renderer documents the vertex inputs its
  programs receive on `VoxelPrograms`. Packs that need their own vertex
  stage, render state, bind group or extra passes (shadow, main, extra)
  draw terrain with `VoxelRenderer::prepare_pass` ([Voxels](voxel.md)).

Voxel Blocks ships the `dusk` pack (`assets/pipelines/dusk`: dusk sky from
depth, distance haze, half-resolution bloom, grade, vignette); run it with
`--pipeline examples/voxel-blocks/assets/pipelines/dusk/pipeline.json`.
The `sunlit` pack (`assets/pipelines/sunlit`) adds sun shadows over near
and far terrain from its shadow map, lit by the normal G-buffer.
`tests/render.rs` checks both packs against golden images, and far (LOD)
terrain on its own.

## Passes with your own programs

A pipeline file needs shaders written for Quasar. `quasar_render_graph::passes`
runs full-screen passes whose shaders already exist: GLSL or HLSL compiled to
SPIR-V, packs in another game's format, the post passes of an older renderer.
SPIR-V needs the `spirv` feature (of `quasar` or `quasar-render-graph`).

```rust,ignore
use quasar_render_graph::passes::*;

let mut passes = GamePasses::new(gpu, GamePassesDesc {
    name: "post".into(),
    // Textures of the game, given to each run.
    externals: vec![
        PassExternal::new("scene", TextureFormat::Rgba16Float),
        PassExternal::new("depth", TextureFormat::Depth32Float),
        PassExternal::new("frame", frame_format),
    ],
    // Textures the passes own.
    targets: vec![PassTarget::new("colortex1", TextureFormat::Rgba16Float).ping_pong().mipmaps()],
    buffers: vec![PassBuffer::new("composite_scalars", 128)],
    passes: vec![
        GamePass::new("composite", PassShader::spirv(composite_fragment))
            .vertex(PassShader::spirv(composite_vertex), 3, ClipY::Down)
            .buffer(0, 0, "composite_scalars")
            .texture(0, 1, "scene", PassSampler::LINEAR)
            .texture(0, 2, "depth", PassSampler::NEAREST)
            .texture(0, 3, "colortex1", PassSampler::LINEAR)
            .output("colortex1")
            .flip("colortex1"),
        GamePass::new("final", PassShader::spirv(final_fragment))
            .texture(0, 1, "colortex1", PassSampler::MIPMAPPED)
            .mips("colortex1")
            .output("frame"),
    ],
    ..Default::default()
})?;

// Each frame:
passes.set_buffer(gpu, "composite_scalars", &std140_bytes)?;
passes.step_mut("composite").unwrap().clears =
    vec![PassClear { name: "colortex1".into(), color: fog, first_write: true }];
let commands = passes.run(gpu, (width, height), &[
    ("scene", &scene), ("depth", &depth), ("frame", &ctx.target.color),
])?;
```

- **Bindings** go by `(group, binding)`: `texture`, `sampler`, `buffer`. A
  pass may list more than its shader uses, so one list can serve a whole
  pack. Only what a shader uses is bound and counts toward the device's
  limits. GLSL's combined `sampler2D` works: Quasar splits it and gives the
  shader the sampler named with the texture. Arrays of them don't.
- **Depth and 32-bit float** textures are always sampled as nearest through
  a `sampler2D`, because most devices can't filter them. A shadow sampler
  (`PassSampler::LINEAR.compare(...)`) does filter.
- **Buffers** hold raw bytes in the shader's own layout, as uniform or
  storage blocks. All passes of a frame see the last bytes written before it
  is submitted, so passes that need different values get a buffer each.
- **Buffers of the game**: name them in `buffer_externals`, bind them with
  `buffer` like the others, and give each run the part to read:
  `passes.run_with(gpu, size, &textures, &[("frame_block",
  blocks.slice(256..448))])`. Earlier commands of the same submission can
  write the bytes, and two runs can read different parts. A part starts at a
  multiple of the device's `min_uniform_buffer_offset_alignment` (at most
  256).
- **The clip space** of a vertex program is `ClipY::Up` (WGSL, HLSL) or
  `ClipY::Down` (GLSL for Vulkan, and OpenGL programs whose textures start at
  the bottom row). Without a vertex program, one triangle covers everything,
  with its texture coordinate at location 0.
- **Blending** is for each output: `blended("frame", BLEND_ADD)`,
  `BLEND_ADD_ALPHA`, `BlendState::ALPHA_BLENDING` or your own.
- **Ping-pong targets** have a front, which passes read, and a back, which
  they write. They swap only after a pass that says so (`flip`), and stay
  that way into the next frame. `BindingSource::Texture` can read the
  `Side::Back`, which after a flip holds the copy from before it.
- **Steps**: `step_mut(pass)` changes from frame to frame whether a pass
  runs, what it clears and to which colour, the mips rebuilt before it and
  the flips after it. An output that isn't cleared keeps what it holds.
- **Anywhere in the frame**: call `run` in a `RenderFeature` of your own,
  between two others, or in a `PostProcess`. Passes read and write the
  externals, so `ctx.target` can be both an input of one pass and the output
  of another. `target(name, side)` gives a target's texture, to draw into it
  before the passes (after `resize`).
- `GamePasses::new` compiles everything and names the pass, the shader's
  variable and its binding in each error. `with_cache` takes a pipeline cache
  ([Render submission](render-submission.md)).

## Starfall

Starfall renders through the composer: `starfall::render::WorldFeature`
(order 0) and `HudFeature` (order 100) read a `Shown` world and, when a menu
or console is open, a borrowed `Ui`. `tests/render.rs` checks that
submit-thread frames match inline frames pixel for pixel.
