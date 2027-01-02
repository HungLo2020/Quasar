# The renderer

Quasar's standard renderer draws every component on the screen: meshes,
sprites, particles, terrain, UI. This page is for extending it. You can add
your own passes to a frame, replace the built-in ones, run a shader pack over
the picture, reuse SPIR-V shaders you already have, or compose frames without
the ECS.

If you only want fog, bloom or color changes, use a
[`Look`](rendering-3d.md#fog-bloom-and-color) instead.

Use the guide that matches your task:

| Task | Read |
| --- | --- |
| Configure cameras, models, lights and effects | [3D scenes](rendering-3d.md) |
| Draw with the library, without ECS components | [3D rendering library](render-3d-library.md) |
| Add a pass to the standard renderer | [Adding your own drawing](#adding-your-own-drawing) |
| Run an existing shader pack or SPIR-V program | [Shader packs](#shader-packs), [Using existing shaders and SPIR-V](#using-existing-shaders-and-spir-v) |
| Own the whole frame and submission sequence | [Composing frames yourself](#composing-frames-yourself) |

## How a frame is drawn

`StandardRenderPlugin` runs these steps each frame:

| `Step` | What happens |
|---|---|
| `Prepare` | Load files, upload data, pose models. Nothing is drawn |
| `View` | Get ready for one camera: cull, sort, turn towards it. Runs again for each [camera with a picture](rendering-3d.md#cameras-that-draw-into-a-picture) |
| `Shadows` | Shadow maps |
| `Reflections` | Only while a [`ReflectionProbe`](realistic-lighting.md) is updated: the scene is drawn into the probe |
| `Solid` | Solid objects. The target is cleared first |
| `AfterSolid` | Drawing that reads the depth of solid objects: ambient occlusion, the sky, outlines, sun rays |
| `SeeThrough` | Transparent objects, water, tile maps, sprites, particles and text, sorted by layer and then from far to near |
| `AfterSeeThrough` | Rain and snow |
| `Post` | 2D light, shader packs, bloom, tone mapping |

The UI is drawn after the last step.

Cameras with a picture come between `Shadows` and `Reflections`. For each, the steps from
`View` to `AfterSeeThrough` run with its `view` and target, and `ctx.is_picture()` is
true. `Post` follows, except for parts with a scene target of their own. So do what depends on the camera in
`View`, not in `Prepare`.

The code that draws in these steps is split into *parts*. Within a step, parts run
in the order of their number:

| Part | Order | Part | Order |
|---|---|---|---|
| `ambient occlusion` | -50 | `sprites` | 1 |
| `sky` | -40 | `particles` | 10 |
| `terrain` | -30 | `weather` | 20 |
| `foliage` | -25 | `water` | 30 |
| `voxels` | -20 | `lights 2d` | 50 |
| `tile maps` | -10 | `shader pack` | 90 |
| `objects` | 0 | `looks` | 100 |

`objects` draws meshes, models and world text.

## Adding your own drawing

Implement `StandardPart` and add it to `StandardParts`. This one draws a
grid of cubes with the [3D rendering library](render-3d-library.md), without
an entity for each cube:

```rust
use quasar::frame::GraphicsResult;
use quasar::render_3d::{
    Lighting, LitMaterial, Mesh, MeshData, PassOptions, SurfaceDraw3D, SurfaceRenderState3D,
};
use quasar::render_standard::{StandardPart, StandardParts, Step, StepContext};

struct Cubes {
    renderer: SurfaceRenderState3D,
    mesh: Mesh,
    white: quasar::gal::TextureView,
}

impl StandardPart for Cubes {
    fn name(&self) -> &str {
        "cubes"
    }

    fn draw(&mut self, step: Step, ctx: &mut StepContext<'_>) -> GraphicsResult<()> {
        if step != Step::Solid {
            return Ok(());
        }
        let draws: Vec<_> = (0..100)
            .map(|i| SurfaceDraw3D {
                mesh: &self.mesh,
                model: quasar::math::Mat4::from_translation(Vec3::new(
                    (i % 10) as f32 - 4.5,
                    0.3,
                    (i / 10) as f32 - 12.0,
                )),
                material: LitMaterial::textured(&self.white).into(),
            })
            .collect();
        self.renderer.set_fog(ctx.fog())?;
        let prepared = self.renderer.prepare(
            ctx.gpu,
            ctx.target,
            ctx.view.lit_camera(),
            Lighting { ambient: ctx.view.ambient, lights: ctx.lights, ..ctx.lighting() },
            &draws,
            None,
            PassOptions::load(),
        )?;
        ctx.submit(prepared.commands);
        Ok(())
    }
}

StandardParts::of(app.world_mut()).add(5, "cubes", |gpu| {
    let pixel = [255; 4];
    let (_, white) = quasar::frame::rgba8_texture(gpu, "white", 1, 1, &pixel)?;
    Ok(Box::new(Cubes {
        renderer: SurfaceRenderState3D::new(gpu, 32, 0)?,
        mesh: MeshData::cuboid([0.3; 3]).upload(gpu)?,
        white,
    }))
});
```

`PassOptions::load()` keeps what earlier parts drew, and `set_fog` fades the cubes
into the scene's fog, which isn't added for you. Any code that makes wgpu
command buffers works in place of `renderer`; hand them to `ctx.submit`.

`StepContext` has what a part needs to match the rest of the scene:

| Member | Contents |
|---|---|
| `gpu` | Device and queue |
| `target` | Color and depth to draw into |
| `output` | Where the finished frame goes, for `Post` |
| `view` | Camera matrices, position, background and ambient light. With [`EdgeSmoothing::Temporal`](rendering-3d.md#smooth-edges), each frame is drawn a fraction of a pixel off. `steady` is the matrix without that |
| `lights`, `shadows` | The scene's lights and their shadow maps |
| `snapshot` | [Values from your game](#passing-data-from-the-game) |
| `look()`, `fog()` | The [`Look`](rendering-3d.md) and fog at the camera |
| `realistic()` | The scene's [`Lighting3d`](realistic-lighting.md), if any |
| `lighting()`, `light(color)` | Color settings for the 3D library, and a conversion for colors in your own shaders |

The trait has more methods, which you implement only when needed:

- `shadow_casters` returns meshes that cast shadows. For geometry the 3D
  library can't draw, return `true` from `casts_shadows` and draw into
  `ctx.shadow_maps` during `Shadows`. Begin each pass with `map.depth.pass(&mut encoder, "name")`,
  because a map is a part of a larger texture.
- `shadow_stamp` lets shadow maps be kept while nothing moves. Return a
  number that changes whenever your shadows in that map do. Without it, every
  map is drawn again in every frame as soon as your part casts shadows.
- `see_through` lists transparent objects with their distance, and
  `draw_see_through` draws the ones it is given. The renderer sorts them
  among all other transparent objects.
- `scene_target` makes the frame draw into a texture of yours, which you then
  process into `ctx.output` during `Post`.
- `moved` lists what moved by itself since the last frame, so that
  [`EdgeSmoothing::Temporal`](rendering-3d.md#smooth-edges) can follow it.
  Do the work for it only when `ctx.adds_up()` is true.
- `sky` supplies a sky for reflections, and `bounces` the surfaces that
  [bounced light](realistic-lighting.md) reflects from.

### Replacing and turning off parts

Adding a part under an existing name replaces that part, including built-in
ones. Parts can change while the game runs:

```rust
use quasar::render_standard::StandardParts;

let mut parts = StandardParts::of(app.world_mut());
parts.set_enabled("weather", false);
parts.remove("looks");
```

The `own_step` example replaces `looks` with a comic shader and writes a
picture ([source](https://github.com/HungLo2020/Quasar/blob/main/crates/quasar-render-standard/examples/own_step.rs)):

```sh
cargo run -p quasar-render-standard --example own_step -- comic.png
```

### Passing data from the game

Parts can't query the ECS, because the frame may be drawn while the next tick
runs. Copy what they need in the `Extract` schedule, and read it by type from
`ctx.snapshot`:

```rust
use quasar::render_graph::runtime::Extracted;

struct Wind(Vec3);

fn extract_wind(mut frame: ResMut<Extracted>) {
    frame.insert(Wind(Vec3::X));
}
app.add_systems(Extract, extract_wind);
```

In the part, `ctx.snapshot.get::<Wind>()` returns the value.

### Drawing after the frame

`StandardRenderPlugin::with_features` adds a feature that runs after the
standard renderer:

```rust
use quasar::render_graph::RawPass;

app.add_plugins(StandardRenderPlugin::with_features(|_gpu, composer| {
    composer.add(10, RawPass::new("overlay", |ctx| {
        let encoder = ctx.gpu.encoder("overlay");
        // Record passes into `ctx.target` here.
        Ok(vec![encoder.finish()])
    }));
    Ok(())
}));
```

Orders above 0 draw on top of the scene. The UI has order 1,000,000.

## Shader packs

A shader pack is a JSON file with WGSL shaders that process the finished scene.
Players can install one without rebuilding the game. Add it as a component:

```json
{
  "id": "shaders",
  "components": {
    "ShaderPack": {
      "file": "packs/dusk/pipeline.json",
      "options": { "bloom": true },
      "buffers": { "look": [0.55, 0.42, 0.62, 0.0] }
    }
  }
}
```

`options` and `buffers` override values in the pack, and `enabled` turns it on
and off. Edited shaders reload within a second. If a scene has several packs,
the first one is used.

### Writing a pack

`pipeline.json` lists textures and the passes that fill them:

```json
{
  "format": 1,
  "name": "dusk",
  "targets": [{ "name": "glow", "format": "rgba16float", "scale": 0.5 }],
  "buffers": [{ "name": "look", "values": [0.55, 0.42, 0.62, 0.0] }],
  "options": [{ "name": "bloom", "value": true }],
  "passes": [
    { "name": "bright", "inputs": ["scene"], "output": "glow",
      "condition": "bloom", "shader": { "path": "bright.wgsl" } },
    { "name": "final", "inputs": ["scene", "glow"], "buffers": ["look"],
      "output": "output", "shader": { "path": "final.wgsl" } }
  ]
}
```

Passes run in order, and the last one writes `output`. Each shader has a
function `fs`. The pass's inputs are declared for you under their names:

```wgsl
@fragment
fn fs(in: QuasarVertex) -> @location(0) vec4<f32> {
    let color = textureSample(scene, quasar_sampler, in.uv).rgb;
    let halo = textureSample(glow, quasar_sampler, in.uv).rgb;
    return vec4(color * look.v[0].rgb + halo, 1.0);
}
```

A shader can use:

| Name | What it is |
|---|---|
| `in.uv`, `in.position` | Texture coordinate and pixel position |
| `scene`, `depth` | The scene's color and depth (`depth` is a `texture_depth_2d`) |
| `shadow` | The sun's shadow map, if the pack has a `shadow` entry |
| Names of targets and images | Results of earlier passes, and PNG files of the pack |
| `look.v[0]` | A buffer, as an array of `vec4<f32>` |
| Names of options | Constants |
| `quasar_sampler`, `quasar_repeat_sampler`, `quasar_point_sampler` | Samplers |
| `quasar` | `time`, `frame`, `resolution`, `inverse_view_projection`, `camera_position`, `sun_direction` |
| `quasar_world(uv, depth)` | Position of a pixel relative to the camera |
| `quasar_shadow(position, bias)` | How much sunlight reaches such a position |

Mistakes in a pack, such as a misspelled input or a shader error, are printed
on the console, and the game keeps running.

Target formats are `rgba8unorm`, `rgba8unorm_srgb`, `rgba16float`,
`rgba32float`, `r32float`, `rg32float`, `r16float`, `rg16float`, `r8unorm` and
`rgb10a2unorm`. The 32-bit float formats can't be sampled with filtering.

Packs can also have:

| Entry | Use |
|---|---|
| `"size": [w, h]` on a target | A fixed size instead of `scale` |
| `"keep": true`, `"clear_color"` | Keep a target's contents between frames, or clear it to a color |
| `"mipmaps": true` | Build mipmaps after each write |
| `"mip_filter": "linear"` | Build them like a chain of blits, see [mip levels](#textures-of-your-own) |
| `"ping_pong": true` | Two copies, so a pass can read last frame's result. Can't be combined with `keep` |
| `"images": [{"name": "noise", "path": "noise.png"}]` | Images from the pack |
| `"outputs": ["a", "b"]` on a pass | Write several targets at once |
| `"compute": {"workgroup": [8, 8]}` on a pass | A compute shader with a function `cs` |
| `"condition": "quality >= 2"` on a pass | Run it depending on an option. Also `"bloom"` and `"!bloom"` |
| `"shadow": {"size": 2048, "extent": 64, "depth": 192}` | A shadow map around the camera, from the first directional light |
| `"gbuffers": [{"name": "normal", "format": "rgba16float"}]` | World normals. With the component, only block worlds write them |

Voxel Blocks has two complete packs, `dusk` and `sunlit`, in
[`assets/pipelines`](https://github.com/HungLo2020/Quasar/tree/main/examples/voxel-blocks/assets/pipelines):

```sh
cargo run --release -p voxel-blocks -- --pipeline examples/voxel-blocks/assets/pipelines/dusk/pipeline.json
```

### Running a pack from code

`DataPipeline` in `quasar::render_graph::pipeline` loads and runs a pack without
the component. Draw the scene into `scene_target`, set `post_inputs`, and call
`run`. `set_option` and `set_buffer` change values at run time, and
`DataPipeline::with_files` reads a pack from an archive or another source.

With `DataPipeline`, a pack can also replace the shaders that draw the scene.
Its `"programs"` entry names one for each kind of geometry (`terrain_solid`,
`terrain_cutout`, `terrain_translucent`, `entities`, `hand`, `sky`, `weather`,
`shadow`). `geometry_program` returns the shader, and your code passes it to
the [voxel renderer](voxel.md) or to `SurfaceRenderState3D`. The `ShaderPack`
component ignores this entry.

## Using existing shaders and SPIR-V

`GamePasses` runs full-screen passes whose shaders weren't written for Quasar,
such as GLSL compiled to SPIR-V. You say what goes in each group and binding,
and the shaders stay as they are. SPIR-V needs the `spirv` feature; WGSL and
naga modules always work.

<!-- sample: let gpu = &quasar::frame::Gpu::headless()?; let (blur, finish): (Vec<u32>, Vec<u32>) = (vec![], vec![]); let block = [0u8; 64]; let (scene, frame): (quasar::frame::RenderTarget, quasar::frame::RenderTarget) = todo!(); -->
```rust
use quasar::gal::TextureFormat;
use quasar::render_graph::passes::*;

let mut passes = GamePasses::new(gpu, GamePassesDesc {
    name: "post".into(),
    // Textures that you own and pass to each run.
    externals: vec![
        PassExternal::new("scene", scene.format),
        PassExternal::new("frame", frame.format),
    ],
    // Textures that the passes own.
    targets: vec![PassTarget::new("bloom", TextureFormat::Rgba16Float).scale(0.5)],
    buffers: vec![PassBuffer::new("blur_block", 64)],
    passes: vec![
        GamePass::new("blur", PassShader::spirv(blur))
            .texture(0, 0, "scene", PassSampler::LINEAR)
            .buffer(0, 1, "blur_block")
            .output("bloom"),
        GamePass::new("final", PassShader::spirv(finish))
            .texture(0, 0, "scene", PassSampler::NEAREST)
            .texture(0, 1, "bloom", PassSampler::LINEAR)
            .output("frame"),
    ],
    ..Default::default()
})?;

// Every frame:
passes.set_buffer(gpu, "blur_block", &block)?;
let commands = passes.run(gpu, frame.size(), &[
    ("scene", &scene.color),
    ("frame", &frame.color),
])?;
```

- **Samplers.** GLSL's combined `sampler2D` works, but arrays of them don't.
  Depth and 32-bit float textures are sampled without filtering through it.
- **Buffers** hold bytes in the shader's own layout, such as std140. All passes
  of a frame see the last bytes you wrote, so give passes with different values
  a buffer each. To bind part of a buffer of your own, list it in
  `buffer_externals` and call `run_with`. The part must start at a multiple of
  the device's `min_uniform_buffer_offset_alignment`.
- **Vertex shaders** are optional. Give one with `vertex(shader, count, clip)`,
  with `ClipY::Down` for GLSL written for Vulkan and `ClipY::Up` for WGSL and
  HLSL. Without one, a triangle covers the screen and passes its texture
  coordinate at location 0.
- **Blending** is set per output: `blended("frame", BLEND_ADD)`.
- **Ping-pong targets** swap only after a pass that names them with `flip`. Passes
  read the front and write the back. If you draw the scene into the front with
  `target("scene", Side::Front)`, a sky or a decal goes over it with
  `blended_over`, or with `output_over` if its shader uses `discard`.
- **Per-frame changes.** `step_mut("blur")` turns a pass on or off and changes
  its clear colors, mipmaps, flips and work groups.

A pass can also do without a shader. `GamePass::step` clears any number of textures,
rebuilds mipmaps and flips. For example, to start each frame with an empty scene:

```rust
use quasar::gal::Color;
use quasar::render_graph::passes::{GamePass, Side};

GamePass::step("begin")
    .clear("scene", Color::BLACK) // the back
    .clear_side("scene", Side::Front, Color::BLACK);
```

Textures of the same size are cleared together, as many in one render pass as the
graphics card allows.

### Writing depth

A pass can put another picture into a scene, such as distant land that you draw into
textures of its own. Then later draws and effects have to know how deep it is. Name the
depth texture with `depth`, and let the program say the depth of each pixel. Where it is
in front of what is there, its color and depth replace that:

```rust
use quasar::gal::CompareFunction;
use quasar::render_graph::passes::{GamePass, PassSampler, PassShader};

let land = "
    @group(0) @binding(0) var color: texture_2d<f32>;
    @group(0) @binding(1) var depth: texture_depth_2d;
    struct Out {
        @location(0) color: vec4<f32>,
        @builtin(frag_depth) depth: f32,
    }
    @fragment
    fn fs(@builtin(position) at: vec4<f32>) -> Out {
        let p = vec2<i32>(at.xy);
        return Out(textureLoad(color, p, 0), textureLoad(depth, p, 0));
    }";
GamePass::new("land", PassShader::wgsl(land, "fs"))
    .texture(0, 0, "land color", PassSampler::NEAREST)
    .texture(0, 1, "land depth", PassSampler::NEAREST)
    .output_over("scene")
    .depth("scene depth", CompareFunction::Less);
```

`scene depth` is an external with a depth format. A pass can also write only depth, without
an output. If the two pictures have different near and far planes, convert the depth in the
program. A pass can't read the depth texture that it writes.

### Compute passes

`GamePass::compute` runs a compute program, for things like light that spreads
through a volume, a histogram or a fluid. Compute and full-screen passes can be
mixed in one list, and a pass sees what the ones before it wrote.

<!-- sample: let gpu = &quasar::frame::Gpu::headless()?; let (spread, finish): (Vec<u32>, Vec<u32>) = (vec![], vec![]); let frame: quasar::frame::RenderTarget = todo!(); -->
```rust
use quasar::gal::TextureFormat;
use quasar::render_graph::passes::*;

let mut passes = GamePasses::new(gpu, GamePassesDesc {
    name: "light".into(),
    externals: vec![PassExternal::new("frame", frame.format)],
    targets: vec![
        PassTarget::new("light", TextureFormat::Rgba16Float).volume(128, 64, 128).ping_pong(),
    ],
    buffers: vec![PassBuffer::new("blocks", 128 * 64 * 128 / 8)],
    passes: vec![
        // Reads one copy of the volume, writes the other, then swaps them.
        GamePass::compute("spread", PassShader::spirv(spread), [32, 16, 32])
            .image(0, 0, "light", Side::Front)
            .image(0, 1, "light", Side::Back)
            .buffer(0, 2, "blocks")
            .flip("light"),
        GamePass::new("show", PassShader::spirv(finish))
            .texture(0, 0, "light", PassSampler::LINEAR)
            .output("frame"),
    ],
    ..Default::default()
})?;

// The number of work groups can change every frame.
passes.step_mut("spread").expect("a pass").groups = [32, 8, 32];
let commands = passes.run(gpu, frame.size(), &[("frame", &frame.color)])?;
```

- **Storage textures** are bound with `image`, also in full-screen passes. The
  shader says whether it reads or writes. Its format must be the texture's, and
  a texture of your own needs `TextureUsages::STORAGE_BINDING`. To write one
  mip level, pass a view of that level as an external.
- **Reading and writing one texture** in the same program works on every device
  only for `R32Float`, `R32Uint` and `R32Sint`. For other formats, use a
  ping-pong target as above.
- **Storage buffers** that a shader writes keep their contents from run to run,
  and start as zeros.

### In the middle of your own commands

`run` returns a command buffer of its own. If you record a frame with one
encoder, `record` puts the passes between your own ones, so you don't have to
split it:

<!-- sample: let gpu = &quasar::frame::Gpu::headless()?; let frame: quasar::frame::RenderTarget = todo!(); let mut passes: quasar::render_graph::passes::GamePasses = todo!(); -->
```rust
let mut encoder = gpu.encoder("frame");
// Your passes, then these, then more of yours.
passes.record(gpu, &mut encoder, frame.size(), &[("frame", &frame.color)], &[])?;
gpu.queue.submit([encoder.finish()]);
```

A wrong or missing name is an error before anything is recorded. Mistakes that
only the device finds, such as too many work groups, show when you finish the
encoder.

### Compiling without a pause

`GamePasses::new` compiles every program, which can take longer than a frame, although
it uses all processors. Call it on another thread, such as in a [job](jobs.md), and use the passes once
they are there. A run compiles none of your programs. `with_cache` makes the next
start of the game faster.

### Changing the passes

When a graphics option adds a pass or a shader file changes, `set_passes` takes the
whole new list and compiles only the passes that are new or different. Targets and
buffers that are described as before keep their contents, so temporal effects don't
flash:

<!-- sample: let gpu = &quasar::frame::Gpu::headless()?; let mut passes: quasar::render_graph::passes::GamePasses = todo!(); let changed: quasar::render_graph::passes::GamePassesDesc = todo!(); -->
```rust
passes.set_passes(gpu, changed, None)?;
```

With an error, the old passes stay. What you changed with `step_mut` starts again from
the new list.

To compile on another thread, make new `GamePasses` there and hand them over with
`passes.replace(next)`. They take over the targets and buffers in the same way.

You can also start with targets and no passes. Call `resize`, draw into the targets, and
add the passes with `set_passes` once you know every format.

### Checks in your programs

wgpu adds checks to every program, so that a wrong index or an endless loop can't
crash the driver: a limit on every array index, a counter in every loop and a guard
on every integer division. For a program that you trust, you can leave some out:

<!-- sample: let words: Vec<u32> = vec![]; -->
```rust
use quasar::gal::ShaderRuntimeChecks;
use quasar::render_graph::passes::PassShader;

let mut checks = ShaderRuntimeChecks::checked();
checks.force_loop_bounding = false;
// SAFETY: every loop in it ends.
let march = unsafe { PassShader::spirv(words).with_checks(checks) };
```

`ProgramSource::with_checks` does the same for the programs of voxel passes and of the
records and models that you draw yourself.

Measure before you do. In our test a tight loop became 20% faster without its
counter, and a program with many array and texture reads 5 to 10% slower without the
other checks.

### Steps that share a render pass

Steps in a row that draw over the same targets, such as a sky, its stars and its sun,
are drawn in one render pass, which saves integrated graphics cards a lot of memory
traffic. You don't have to do anything for it. A step starts a new pass if it clears a
target, makes mip levels, uses storage textures or writes to a buffer.
`GamePasses::render_passes` returns how many the last run took.

To find out how long each step takes on the graphics card, use `record_steps`, see
[Times of single passes](profiling.md#times-of-single-passes).

### Steps in a render pass of the frame

A feature often draws a step or two between draws that go into the frame's own color
and depth: a fade, or fog over the distance. `record_frame` draws them into the render
pass that is already open there, so that the graphics card doesn't store and load the
whole picture in between. Tell each step with `within` what that pass draws to:

<!-- sample: let (mut desc, frame, size): (quasar::render_graph::passes::GamePassesDesc, &mut quasar::render_graph::FrameRecorder<'_>, (u32, u32)) = todo!(); let (gpu, color, depth): (&quasar::frame::Gpu, quasar::gal::TextureView, quasar::gal::TextureView) = todo!(); -->
```rust
use quasar::gal::TextureFormat;
use quasar::render_graph::passes::{GamePasses, PassFormats};

let open = PassFormats {
    colors: vec![TextureFormat::Rgba16Float],
    depth: Some(TextureFormat::Depth32Float),
    samples: 1,
};
for pass in &mut desc.passes {
    pass.within = vec![open.clone()];
}
let mut fades = GamePasses::new(gpu, desc)?;

// In `record`, every frame:
frame.pass_into(&[&color], Some(&depth), size); // The scene.
fades.record_frame(frame, size, &[("frame", &color)], &[])?;
frame.pass_into(&[&color], Some(&depth), size); // Goes on in the same pass.
```

The pass may have more textures than the step draws to, such as the depth here. They
stay as they are. A step gets a render pass of its own, with the same result, if

- the open pass has other formats, or doesn't begin with the views the step draws to
- the step reads a texture that the pass draws to, its depth included
- the step clears something, makes mip levels, or writes storage textures or buffers
- the textures have mip levels, or the [GPU is timed](profiling.md#times-of-single-passes)

`render_passes` doesn't count the steps drawn this way, so 0 means that all of them were.
Each entry of `within` is one more pipeline to compile in `GamePasses::new`.

### Mistakes in a list

A pass may list bindings its shader doesn't use. A shader that uses a binding
the pass doesn't list is an error that names the pass and the variable.

## Taking screenshots

`screenshot` draws the current state of an app without a window and returns
RGBA pixels. `write_png` needs the `png` feature:

```rust
let size = (960, 540);
let pixels = quasar::render_standard::screenshot(&mut app, size)?;
quasar::frame::Image::new(size.0, size.1, pixels)?.write_png("shot.png")?;
```

In a running game, set `RenderRequests::picture` to a size. The next frame is
also drawn at that size without the UI, and appears in `LastFrame::picture`:

```rust
use quasar::render_graph::runtime::{LastFrame, RenderRequests};

fn photo(
    input: Res<Input>,
    mut requests: ResMut<RenderRequests>,
    mut last: ResMut<LastFrame>,
) {
    if input.0.pressed(Key::F12) {
        requests.picture = Some((1920, 1080));
    }
    if let Some(picture) = last.picture.take() {
        let _ = picture.write_png("photo.png");
    }
}
```

## Vertical sync and frame latency

The game waits for the display by default. Change that with a resource, at
any time, for example from a settings menu:

```rust
use quasar::frame::Presentation;
use quasar::gal::PresentMode;
use quasar::render_graph::runtime::WindowPresentation;

app.insert_resource(WindowPresentation(Presentation {
    mode: PresentMode::Mailbox, // no limit and no tearing
    latency: 2,
    own_thread: true,
    unfinished: Some(2),
}));
```

- `AutoVsync` waits for the display, but may tear when a frame is late. `Fifo` never
  tears. `AutoNoVsync` doesn't wait. If the display has no such mode, the game uses the
  closest automatic one.
- `latency` is how many frames may wait to be shown, 3 by default. More of them can
  raise the frame rate when the graphics card is the slow part. Fewer make the game
  answer sooner.
- `own_thread` shows frames on another thread, while the next one is already recorded. It
  is off by default. Turn it on for a high frame rate without vertical sync when the
  processor is the limit. It only helps if a frame starts in textures of its own, as with
  a post-process, because features that draw straight into the window wait for its image
  first. It works with and without a [`SubmitThread`](#rendering-on-another-thread).
  When the graphics card is the limit it gains nothing, so measure it on both kinds of
  computers.
- `unfinished` is how many frames the graphics card may still have to finish when the game
  goes on to the next one. There is no limit by default. `latency` only counts frames that
  wait to be shown, so on a slow graphics card more of them can pile up: the game then
  answers late, and its frame times can jump. `Some(2)` or `Some(1)` prevents that, and
  `Some(0)` costs frames per second. With frames of 19 ms on a software renderer,
  `Some(1)` cut the time from the start of a frame to its picture from 58 to 39 ms at the
  same frame rate, and `Some(0)` to 22 ms with 15 % fewer frames. In a real game, 1 was
  best for heavy scenes of about 50 frames a second. In light scenes of about 180, 1 cost
  8 % of the frames and 2 cost 2 %, with fewer slow ones. You can change it at any time,
  such as when a new quality setting makes frames longer. The other fields make the
  window's images anew, which can cost a frame.

Without components, `FrameSurface` and `SubmitThread` have `set_presentation`.
`FrameSurface::present_modes` lists what the display can do. With `unfinished`, a surface
waits at the end of `present`, and a `SubmitThread` at the end of `submit`, so read the
player's input after that call. To wait at another moment, give the `submission` of a
frame's report to `quasar::frame::wait_until_done`.

## Device features and memory

If your own shaders or textures need more of the graphics card than Quasar's do,
ask for it before the window opens:

```rust
use quasar::frame::GpuOptions;
use quasar::gal::{Features, MemoryHints};
use quasar::render_graph::runtime::WindowGraphics;

app.insert_resource(WindowGraphics {
    gpu: GpuOptions {
        features: Features::FLOAT32_FILTERABLE | Features::BGRA8UNORM_STORAGE,
        memory_hints: MemoryHints::MemoryUsage, // small blocks, for a small game
    },
    ..WindowGraphics::default()
});
```

A card may lack a feature, so check `RenderDevice`'s `device.features()` before you
use it. Without components, pass the options to `FrameSurface::for_window_with` or
`Gpu::request_with`. With `depth: false` the window has no depth texture; the standard
renderer needs one.

On Vulkan, a game also keeps its compiled shaders, so that it starts faster the next
time. They are in the player's cache folder, such as `~/.cache/<program>/pipelines`. A
portable game sets another folder in `pipelines`, and `None` keeps nothing. For your
own shaders, call `gpu.create_render_pipeline` and `gpu.create_compute_pipeline` in
place of the device's functions, and they are kept too.

## Buffers that change a little

Often a game has all of a buffer's contents at hand in every frame, but only a little of it
changed, such as the bones of the models that move. Hand everything to a `DiffBuffer`. It keeps
a copy and uploads only the blocks of 4 KiB that differ:

<!-- sample: let (gpu, encoder, bones): (&quasar::frame::Gpu, &mut quasar::gal::CommandEncoder, Vec<u8>) = todo!(); -->
```rust
use quasar::frame::{DiffBuffer, StagingBatch};
use quasar::gal::BufferUsages;

// Keep it. It has room for 64 KiB, and grows when it needs more.
let mut buffer = DiffBuffer::new(gpu, "bones", BufferUsages::STORAGE, 64 << 10)?;

// Every frame, before the pass that reads it:
let mut uploads = StagingBatch::new(gpu);
buffer.stage(gpu, &mut uploads, &bones)?;
uploads.encode(encoder);
```

One `StagingBatch` can serve all buffers of a frame, which is cheaper than an upload for each.
Outside a frame, `write` does it at once. Use `buffer.buffer()` in your bindings. If you make a
bind group with it, make it again when `buffer.generation()` has changed.

If a frame fails and its commands are dropped, the next call uploads everything again. For a
buffer that you update in your own way, `StagingBatch::set_if_lost` tells you the same.

## Textures of your own

Your own shaders take any texture. `TextureDesc` in `quasar::frame` creates one in
any format, with mip levels, layers or as a volume, and a `StagingBatch` changes
parts of it during a frame:

```rust
use quasar::frame::{Gpu, MipFilter, MipMaker, StagingBatch, TextureDesc, TextureRegion};
use quasar::gal::{TextureFormat, TextureUsages};

let gpu = Gpu::headless()?;
let picture = vec![255; 256 * 256 * 4];
let atlas = TextureDesc::new("atlas", TextureFormat::Rgba8UnormSrgb, (256, 256))
    .levels(5)
    .also(TextureUsages::RENDER_ATTACHMENT) // for the mip levels
    .filled(&gpu, &picture)?;

let mut encoder = gpu.encoder("textures");
let mut mips = MipMaker::new(); // keep it
mips.make(&gpu, &mut encoder, &atlas, &MipFilter::Average)?;

// Every frame: the tiles that move, in the order they are written.
let mut tiles = StagingBatch::new(&gpu);
let tile = TextureRegion::part((32, 0), (16, 16));
tiles.write_texture(&atlas, &tile, &[0; 16 * 16 * 4])?;
tiles.encode(&mut encoder);
```

| To do this | Use |
|---|---|
| Fill a texture outside a frame | `TextureDesc::filled`, `write_texels` |
| Change many small parts in a frame | `StagingBatch::write_texture` |
| Make mip levels | `MipMaker`, or `write_texels` for each level |
| Copy between textures | `copy_texels` |
| Copy the depth so far, to read it while more is drawn with it | `DepthCopier` |
| Find out what is [hidden behind the depth so far](voxel-rendering.md#leave-out-what-is-hidden) | `DepthPyramid` |
| Read a texture back, for a test or a file | `read_texels`, `read_rgba` |

`Gpu` keeps the memory for a `StagingBatch` from frame to frame, at most 8 MiB, so make
one wherever you need it. `Gpu::free_uploads` frees that memory.

A volume that follows the camera, for light or fog, only needs its new side in each step.
Its narrow sides are packed: a side of 1 x 128 x 256 bytes
uploads 128 KiB, not the 8 MiB that its rows would take on their own.

Bytes are rows without padding, from the top, one layer after the other.
`in_level` and `in_layer` move a `TextureRegion` to another mip level or layer.

`MipMaker` draws each level. For HDR formats such as `Rgba16Float` it can also make all
of them in one compute pass, which is less work for textures that change every frame.
The texture then needs one more usage, so ask for it with
`.also(MipMaker::usage(&gpu, format))`. The targets of `GamePasses` and shader packs do
this already. For such a texture, keep one view for each level and call `make_views`.

`DepthCopier` draws its copy, because the transfer in `copy_texels` makes some graphics
cards, such as AMD's, slower at every later depth test. Keep one, and the views you give it.
A pass that tests against the depth without writing it needs no copy: it can read
the same texture.

Some effects, such as a bloom from another engine, were made with levels that are blitted
from each other with a linear filter. `MipFilter::Linear` makes those. They only differ in sizes
that are odd, where a blit skips a part of the texture. `GamePasses` has it too, with
`PassTarget::mipmaps_by(MipFilter::Linear)`.

An average makes leaves and fences thinner with distance, because their alpha
fades. `MipFilter::Wgsl` takes a function of yours that makes one texel from four.
This one keeps their alpha up:

```rust
use quasar::frame::MipFilter;

let leaves = MipFilter::Wgsl("
    fn mip(a: vec4<f32>, b: vec4<f32>, c: vec4<f32>, d: vec4<f32>) -> vec4<f32> {
        let color = a.rgb * a.a + b.rgb * b.a + c.rgb * c.a + d.rgb * d.a;
        let alpha = a.a + b.a + c.a + d.a;
        return vec4(color / max(alpha, 0.001), min(alpha * 0.4, 1.0));
    }".into());
```

`Depth32Float` can only be drawn to, copied as a whole level and read.

## Composing frames yourself

The standard renderer is built on `quasar-render-graph`, which you can use with
renderers of your own. A `Composer` holds features in order. Each one reads
the frame's data from a snapshot and returns command buffers:

```rust
use quasar::frame::{Gpu, GraphicsResult, OffscreenTarget};
use quasar::render_graph::{
    Composer, FeatureContext, FeatureOutput, OwnedSnapshot, RenderFeature,
};

struct Score(u32);

struct Hud;
impl RenderFeature for Hud {
    fn name(&self) -> &str {
        "hud"
    }
    fn prepare(&mut self, ctx: &FeatureContext<'_>) -> GraphicsResult<FeatureOutput> {
        let score = ctx.snapshot.get::<Score>().map_or(0, |s| s.0);
        let encoder = ctx.gpu.encoder("hud");
        // Record a pass that draws `score` into `ctx.target`.
        let _ = score;
        Ok(FeatureOutput::new(vec![encoder.finish()]))
    }
}

let gpu = Gpu::headless()?;
let target = OffscreenTarget::new(&gpu, 1280, 720)?;
let mut composer = Composer::new();
composer.add(100, Hud);

let mut snapshot = OwnedSnapshot::new(0);
snapshot.insert(Score(3));
let image = composer.render_offscreen(&gpu, &target, &snapshot.view())?;
```

`render_window` draws to a window's `FrameSurface`, and `compose` returns the
command buffers for a target of yours. `set_enabled` and `set_order` change features by name, `set_post` runs a
shader pack at the end, and `last_report` has the CPU time of each feature.

### Sharing passes between features

A frame of many small features spends much of its CPU time on starting render
passes. A feature that has `record` in place of `prepare` can share one with its
neighbours:

```rust
use quasar::frame::GraphicsResult;
use quasar::gal::RenderPipeline;
use quasar::render_graph::{FeatureStats, FrameRecorder, RenderFeature};

struct Stars {
    pipeline: RenderPipeline,
}

impl RenderFeature for Stars {
    fn name(&self) -> &str {
        "stars"
    }
    fn record(&mut self, frame: &mut FrameRecorder<'_>) -> GraphicsResult<FeatureStats> {
        // Copy what changed with `frame.encoder()` first.
        if let Some(pass) = frame.pass()? {
            pass.set_pipeline(&self.pipeline);
            pass.draw(0..6, 0..500);
        }
        Ok(FeatureStats { draws: 1, ..Default::default() })
    }
}
```

| Call | Use it for |
|---|---|
| `pass` | Drawing over the frame, tested against its depth |
| `color_pass` | The same without the depth, such as a HUD |
| `pass_into` | Drawing over textures of yours, such as a G-buffer |
| `clear_into` | The same in a new pass that first clears the textures you give a value |
| `GamePasses::record_frame` | [Your own passes](#steps-in-a-render-pass-of-the-frame), in the open pass where they can be |
| `encoder` | Uploads, compute and passes with other settings |
| `push` | Command buffers you already have |

Neighbours that ask for the same pass go on in it. Everything else ends it, so
do uploads before the first draw. A feature starts with the viewport and
scissor rectangle reset, and sets its own pipeline, bind groups and buffers.
If your depth texture has a stencil, such as `Depth24PlusStencil8`, draws in these passes can
write it and test against it, and `clear_into` sets it to 0 where it clears the depth.
Voxels can share a pass too, see [your own shaders](voxel-rendering.md#your-own-shaders).
Fifty features with one draw each took 0.15 ms of CPU time this way, and 0.62 ms
with a command buffer each. While [the GPU is timed](profiling.md), features
share nothing, so that each has its own time.

### Finding the step that draws it wrong

When a picture is wrong, look at what each step of the frame drew. `picture_steps` makes
the next frame copy the colors and depths that every step drew into:

<!-- sample: let gpu = &quasar::frame::Gpu::headless()?; let draw_a_frame = || (); -->
```rust
let pictures = gpu.picture_steps(""); // "" is every step, "post" only those with it in the name.
draw_a_frame();
gpu.wait()?; // Or ask again some frames later.

std::fs::create_dir_all("steps")?;
for picture in pictures.get().into_iter().flatten() {
    let name = picture.file_name(); // Such as 012-sky-c0 or 012-sky-depth.
    match &picture.image {
        Ok(image) => image.write_png(format!("steps/{name}.png"))?,
        Err(reason) => println!("{name}: {reason}"),
    }
}
```

Sorted by name, the files are in the frame's order, so you can flip through them. With
components, the `RenderDevice` resource has the `Gpu`. It works without a window and with
a software driver too, so a test can save the pictures when it fails.

- Colors are clamped to 0 to 1, without their alpha. Depth is stretched: the smallest
  value is black, the largest white.
- The steps are the same as in [Profiling](profiling.md#times-of-single-passes), including those
  you end with `end_step`. The standard renderer, `GamePasses` and everything drawn with
  `pass`, `pass_into` and `clear_into` tell by themselves what they draw to. For work on
  `frame.encoder()`, such as a pass you begin there or `VoxelRenderer::encode_pass`, call `frame.steps.draws_to(&[&color], Some(&depth))` before
  the step ends. Otherwise the picture shows the frame's target, if the feature asked for it.
- A texture needs the usage `TEXTURE_BINDING` and one sample per pixel. The window's own
  image has no such usage, so its pictures are an error that says so. Draw the frame into
  an `OffscreenTarget` to see that one too.
- The frame needs 8 MB for each picture at 1920 x 1080. Pick steps by name if there are many.

### Work before the window's image

With a window, the frame may have to wait until the screen gives an image back.
`render_window` waits only when something draws to the image, and sends
what was recorded before to the graphics card first. Put features that draw
into textures of their own, such as shadows, at the front, and give them
`record`: it gets the image with `pass`, `color_pass` or `target`, and the size and
format without waiting from `info`. A feature with `prepare` always waits.

With a shader pack from `set_post`, and in the standard renderer with a camera
look or `Lighting3d`, the scene is drawn into a texture, so all of it goes ahead.

`target` and the passes are `None` when the window has no image, such as while it
is minimized. Return early then.

### Work outside a frame

Sometimes a game draws into its own textures when no frame is being made: pages of an
atlas while a level loads, or icons of items. `FrameRecorder::without_target` records such
work with the same code as a feature:

<!-- sample:
struct Icons;
impl quasar::render_graph::RenderFeature for Icons {
    fn name(&self) -> &str { "icons" }
    fn record(&mut self, _: &mut FrameRecorder<'_>) -> quasar::frame::GraphicsResult<quasar::render_graph::FeatureStats> { todo!() }
}
let (gpu, composer): (&quasar::frame::Gpu, &mut quasar::render_graph::Composer) = todo!(); -->
```rust
use quasar::render_graph::{FrameRecorder, RenderFeature, RenderSnapshot};

let snapshot = RenderSnapshot::new(0);
let work = FrameRecorder::without_target(gpu, &snapshot, |frame| {
    if let Some(icons) = composer.feature_mut::<Icons>() {
        icons.record(frame)?;
    }
    Ok(())
})?;
gpu.queue.submit(work.commands);
```

There is no picture to draw over, so `target`, `pass` and `color_pass` are `None`, as with
a window that has no image. Other features don't run, and the composer doesn't count a
frame. While the GPU is timed, `work.gpu_steps` has the times of the steps that ended with
`end_step`.

In an app, the `Gpu` is in the `RenderDevice` resource. With a `SubmitThread`, do this in
`edit`.

### In an app

To use your own composer in a Quasar app instead of the standard renderer, add
`RenderGraphPlugin` and a `RenderSetup`. With the `window` feature the frame
goes to the game's window:

<!-- sample: struct Hud; impl quasar::render_graph::RenderFeature for Hud { fn name(&self) -> &str { "hud" } fn prepare(&mut self, _: &quasar::render_graph::FeatureContext<'_>) -> quasar::frame::GraphicsResult<quasar::render_graph::FeatureOutput> { Ok(Default::default()) } } -->
```rust
use quasar::render_graph::runtime::{RenderGraphPlugin, RenderSetup};
use quasar::render_graph::Composer;

app.add_plugins(RenderGraphPlugin);
app.insert_resource(RenderSetup::new(|_gpu| {
    let mut composer = Composer::new();
    composer.add(100, Hud);
    Ok(composer)
}));
```

Systems in `Extract` fill `Extracted`, as [above](#passing-data-from-the-game).
The `RenderDevice` resource gives any system the renderer's `Gpu`. Clone it for a job that
makes textures or pipelines, and they are made with the same cache as the renderer's.

### Rendering on another thread

`SubmitThread` moves all GPU work to its own thread, so the game can simulate
the next tick while a frame is recorded. The game gets at most one frame ahead of
that thread, and [`unfinished`](#vertical-sync-and-frame-latency) limits how far it
gets ahead of the graphics card.
Build the composer in the closure; it is created on that thread, so features
don't have to be `Send`:

```rust
use quasar::frame::{Gpu, OffscreenTarget};
use quasar::render_graph::runtime::Renderer;
use quasar::render_graph::{Composer, Output, SubmitThread};

let gpu = Gpu::headless()?;
let target = OffscreenTarget::new(&gpu, 1280, 720)?;
let thread = SubmitThread::spawn(gpu, Output::Offscreen(target), |_gpu| Ok(Composer::new()))?;
app.world_mut().insert_non_send(Renderer::threaded(thread));
```

`Output::Surface` draws to a window. An offscreen output is good for tests and recordings
that take the same path as the frames players see:

- `resize` changes the size from the next frame on. With components, call
  `Renderer::resize`.
- `OffscreenTarget::with_format` makes the target in the format of your window, such as
  `Bgra8Unorm`, so that your pipelines fit. Pixels are read back as RGBA all the same.
- `set_presentation` limits the unfinished frames, as for a window.

`RenderRequests::picture` isn't available on a submit thread. Other threads can go on making textures and pipelines with a clone of
the `Gpu`; `SubmitThread::gpu` has it.

To find out which part of a frame is slow, see [Profiling](profiling.md).

### Testing without a graphics card

`Gpu::headless` draws without a window, but still needs a driver. For tests of your own
drawing code there is a device that needs none. Turn on the `noop` feature for your tests:

```toml
[dev-dependencies]
quasar = { git = "https://github.com/HungLo2020/Quasar", features = ["noop"] }
```

```rust
use quasar::frame::{Gpu, OffscreenTarget, validation_scope};
use quasar::render_graph::{Composer, RenderSnapshot};

let gpu = Gpu::without_card()?;
let target = OffscreenTarget::new(&gpu, 320, 180)?;
let mut composer = Composer::new();
// Add your features here.
let snapshot = RenderSnapshot::new(0);
validation_scope(&gpu, || composer.render_offscreen(&gpu, &target, &snapshot))??;
assert_eq!(composer.last_report().features.len(), 0);
```

Your code runs as it does in the game. Textures, pipelines and passes are checked, so a pipeline
that doesn't fit its target is an error here too. But no shader runs, and textures that you read
back are all zeros. Test pictures with `Gpu::headless`. The device also has large limits, so it
can't tell what a player's graphics card is able to do.

If your game asks for device features, pass the same `GpuOptions` to
`Gpu::without_card_with`. A texture can only do what WebGPU promises for its format and those
features. Desktop cards can do more, such as storage textures in `R8Uint`; test those with
`Gpu::headless`. To find out what a format can do, ask `gpu.format_features(format)`, which
is right on every device.

Each test can open its own, and they can run side by side. Your game's own build doesn't change.
