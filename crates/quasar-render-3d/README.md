# quasar-render-3d

An optional mesh renderer consuming VulkanicGAL's public API. No window,
application loop, scene graph, ECS, asset decoder, or frame coordinator is
required. This is an initial mesh/material layer, not a full game world renderer.
The default `native` feature forwards upstream Vulkan, Metal, DX12 and GLES;
individual backend features are available. Crates built on it (`quasar-render-voxel`,
`quasar-render-graph`, the editor) depend on it with `default-features = false`, so a
game that asks for one backend (`default-features = false, features = ["vulkan"]`)
gets only that backend through the whole render stack (`tools/check_backend_features.py`
guards this). WGSL and native resource types flow
through VulkanicGAL. No custom backend, shader compiler or retirement engine is
required. See [native graphics migration](../../docs/history/native-wgpu-migration.md).

- `Mesh::upload(&gpu, vertices, indices)` validates and uploads indexed triangles.
- Matrices are `quasar_math::Mat4`: column-major, right-handed, with [0,1] clip depth. `quasar_math` has `look_at`,
  `perspective` and `orthographic` for them.
- `Material::textured(&view)` retains a native texture view. Materials are Clone.
- `Camera3D` supplies explicit projection/view and directional light inputs.
- `RenderState3D::prepare(&gpu, &target, camera, draws, pass)` returns a native,
  single-use command buffer and work statistics.

Caller order and color/depth load/clear policy remain explicit. Native command
buffers retain their resources; releasing owners/caches cannot invalidate already
encoded work. Commands can be dropped or submitted in any order; there is no
three-frame registry or cloned command receipt. Use the same native device for
meshes, sampled views, target and renderer. Ordinary Drop releases owner
references; `release` clears state and marks the renderer released.

Compose world, raw native commands and 2D HUD on one queue. Native wgpu derives
transitions; 2D leaves world depth unchanged. The renderer never acquires or
presents a surface. See [composition](../../examples/composition/README.md).

## Opt-in per-pixel lighting

`LitRenderState3D` adds a forward lighting/material path. `RenderState3D`,
`Camera3D`, `Material`, `Draw3D` and the legacy lighting behavior remains available. Existing consumers do not allocate light buffers or adopt the new
path unless they construct a lit renderer.

```rust
use quasar_math::Mat4;
use quasar_render_3d::{
    Attenuation, ColorSpace, Light, Lighting, LitCamera3D, LitDraw3D,
    LitMaterial, LitRenderState3D, PassOptions,
};

// `gal`, `target`, `mesh` and `texture_view` belong to the application.
let mut renderer = LitRenderState3D::new(&mut gal, 64)?;
let lights = [Light::Point {
    position: [2.0, 3.0, 1.0], color: [1.0, 0.6, 0.2],
    intensity: 2.0, range: 12.0, attenuation: Attenuation::Smooth,
}];
let prepared = renderer.prepare(
    &mut gal, target,
    LitCamera3D { view_projection, position: camera_position },
    Lighting {
        ambient: [0.03, 0.04, 0.06], lights: &lights,
        output_color_space: ColorSpace::Linear,
        ..Default::default()
    },
    &[LitDraw3D {
        mesh: &mesh, model: Mat4::IDENTITY,
        material: LitMaterial::textured(&texture_view),
    }],
    PassOptions::default(),
)?;
// Order `prepared.commands` alongside 2D and custom GAL passes, then submit.
```

The input structs are plain Rust data and borrowed slices. They contain no
entity/node IDs, scene storage, scheduler or application loop. A future ECS or
scene adapter can extract these values from its own storage; an ordinary game
can construct exactly the same values directly. The renderer owns its caches
and native buffers, while applications own meshes, sampled views, targets and GAL.

See [3D lighting architecture](../../docs/lighting-3d.md) for shader extension,
color space, bounded resources, depth transitions, validation and the staged
capability matrix. [Nightwatch](../../examples/nightwatch/README.md) demonstrates
lit world/weapon passes, native GPU passes and a 2D HUD on one device/frame.

## Realistic materials

`ShadingModel::Realistic` shades metal and roughness as they are in the real world, per pixel with a `FinishMap`.
`SurroundingsRenderer` turns a sky, or a cube picture of a room, into soft light and reflections for
`Lighting::indirect`, `AmbientOcclusion` darkens corners and creases, and
`BouncedLightRenderer` finds the light that bounces from one thing to another. `ScreenReflections` lets
smooth things mirror the last frame. See [realistic materials](../../docs/lighting-3d.md#realistic-materials).

## Optional shadows and normal maps

`SurfaceMaterial` wraps `LitMaterial` with a normal map and shadow-reception flag;
`SurfaceRenderState3D` records the extended shading path. Pass `None` for shadows
to use normal maps independently. Existing meshes and legacy/lit APIs are unchanged.

`ShadowRenderState3D` accepts explicit borrowed caster slices and light matrices,
then returns depth-map commands and a native texture-array binding for receivers.
It supports directional and spotlight maps, alpha cutouts, raster/depth/normal
bias, hard comparison and 3×3/5×5 PCF. Default preparation uses independent native
arrays within configured budgets. `prepare_into` accepts a reusable `ShadowTarget`
for ordered whole-frame submission, as used by Nightwatch. There is no required
scene registry, ECS or frame runner. Applications retain
control of map coverage, caster selection, draw order and GAL submission.

See [shadows and normal-mapped surfaces](../../docs/shadows-3d.md) for usage,
resource budgets, ordering/lifetime requirements, shader ABI and limitations.
[Nightwatch](../../examples/nightwatch/README.md) demonstrates sun/flashlight
shadows, moving rigid-part casters, procedural concrete/metal normal maps,
a first-person weapon and a 2D HUD in one GAL frame.

## Instancing and visibility

`with_submission` constructors accept an optional `SubmissionConfig` for the
legacy/lit/surface and shadow renderers. Compatible consecutive opaque draws
share instanced draws with per-instance materials; ordering is preserved.
The optional `visibility` feature reuses quasar-spatial for independent camera
and light-frustum tests against uploaded mesh bounds. The old constructors and
custom WGSL shaders use explicit native bindings.

`work_stats()` separates candidate/visible/culled instances from physical draw
counts and instance upload bytes. Optional `config` and `diagnostics` features
provide existing Config adapters and explicit Diagnostics handles. See
[submission and reusable benchmarks](../../docs/render-submission.md) for APIs,
budgets, shader interfaces, lifetime contracts and example configuration.

## Record batches with your own program

`RecordRenderer` draws many small game-defined records with a game-written
vertex program: billboards, rain and snow, a sky with sun and stars, clouds,
trails, grass, debug lines. The engine knows only their size in bytes.

- `RecordBatch::write(gpu, bytes)` replaces the records and `set_uniform` the
  batch's uniform block. Buffers are kept across frames, and unchanged contents
  upload nothing.
- A `RecordProgram` is a `ProgramSource` (WGSL, or GLSL and SPIR-V with the
  features `glsl` and `spirv`) with its render state: topology, blend and colour
  writes per target, depth, bias, stencil and culling. It reads the records from a
  storage buffer (group 0, binding 0) and the uniform block (binding 1).
  `RecordVertices::Run(n)` makes `n` vertices per record in one draw,
  `Instanced(n)` an instance per record.
- `ProgramSource::shared()` hashes a source once, for renderers that look a
  program up in every pass (`quasar-render-voxel`).
- `encode` records a pass into the caller's encoder and targets, with or without
  depth; `draw` draws inside a render pass the caller has open; `prepare`
  returns a command buffer. `RecordDraw`s run in the order given, each with a
  range of records and the game's own bind groups (group 1 and up).
- Pipelines are made at a program's first use with a set of target formats, or
  ahead of time by `warm_up`. `add_programs` and `warm_up_all` do many at once on
  all processors, for a loading screen. `pipeline_build` compiles on another
  thread while the game keeps drawing (below). `set_pipeline_cache` keeps them for the
  next run (`gpu.load_pipeline_cache` and `save_pipeline_cache` in `quasar-frame`).

```rust
let rain = renderer.add_program(gpu, RecordProgram::wgsl(RAIN_WGSL, RecordVertices::Run(6)))?;
let mut drops = renderer.batch(gpu, 16)?; // bytes per record
drops.write(gpu, bytemuck::cast_slice(&visible))?;
renderer.encode(gpu, &mut encoder, &pass, &[RecordDraw::new(rain, &drops)])?;
```

### Draw through a mask

A mask is a shape drawn into the stencil, a number per pixel next to the depth.
Later draws can then go only inside it, or only outside it: a scope's lens, a
portal, a mirror, a decal kept on one surface, a cut-out in the UI.

```rust
// The lens shape only marks its pixels.
let lens = renderer.add_program(gpu, RecordProgram {
    color_writes: vec![ColorWrites::empty()],
    depth_write: false,
    ..RecordProgram::wgsl(SHAPES, RecordVertices::Run(6)).marking_stencil()
})?;
let sprites = RecordProgram::wgsl(SPRITES, RecordVertices::Run(6));
let inside = renderer.add_program(gpu, sprites.clone().where_stencil(CompareFunction::Equal))?;
let outside = renderer.add_program(gpu, sprites.where_stencil(CompareFunction::NotEqual))?;

let draw = |program, batch| RecordDraw { stencil_reference: 1, ..RecordDraw::new(program, batch) };
renderer.encode(gpu, &mut encoder, &pass, &[
    draw(lens, &lens_shape),
    draw(inside, &reticle),
    draw(outside, &scope_body),
])?;
```

The pass needs a depth format with a stencil, such as
`TextureFormat::Depth24PlusStencil8`, and `PassDepth::clear_stencil: Some(0)`.
With `None` a pass keeps the masks of the one before it. `stencil_reference` is
the number that a mask leaves and later draws compare with, so many masks can
share the programs. `RecordProgram::stencil` takes any other `StencilState`.

### Compile while the game keeps drawing

When the player picks other shaders or a level streams in, there is no loading
screen to hide the work. A `PipelineBuild` does it on a thread of your choice:

```rust
let mut build = renderer.pipeline_build(gpu).with_threads(2);
let glass = build.add_program(glass_program);
build.add_pipeline(PipelineRequest { program: glass, formats, layouts });
let worker = std::thread::spawn(|| build.run()); // or a job of quasar-jobs

// In a later frame, when it is finished:
let installed = renderer.install(worker.join().unwrap());
```

`install` only takes in what is ready. A program can be drawn with from then on,
and its first draw does not wait. One that fails is listed in
`installed.failures`; the others still arrive.

## Models with your own shader and vertex format

A `RecordProgram` can draw indexed models too: a stylised character, plants that
bend, a hologram. The program says what a vertex holds, and each record places
one model.

- `RecordVertices::Model` makes a program that draws models. The draw says which
  ones, so one program and one pipeline serve models of any size.
- `vertex_buffers` lists what the program reads, in your layout.
  `VertexLayout::packed` is for values that simply follow each other. Leave it
  empty to read vertices from a storage buffer by `vertex_index` instead.
- `ModelBuffer` keeps many models in one vertex and one index buffer. `add`
  uploads one, `remove` frees its room, and it grows by itself. You can also fill
  `ModelDraws` with buffers of your own (16 or 32 bit indices).
- A draw takes a list of `ModelRange`s: `model.instances(records)` for a whole
  model, `model.part(indices, records)` for one of its materials.
- Model draws and record draws go in one list and are drawn in its order, so
  see-through models and sprites can be sorted together.

Here is a plant whose vertices carry one extra number, how far the wind bends
them:

```rust
const PLANT: &str = "
struct Plant { position: vec3<f32>, size: f32 }
struct Frame { camera: mat4x4<f32>, wind: vec4<f32> }
@group(0) @binding(0) var<storage, read> plants: array<Plant>;
@group(0) @binding(1) var<uniform> frame: Frame;

struct Out { @builtin(position) position: vec4<f32>, @location(0) shade: f32 }

@vertex fn vs_main(@location(0) at: vec3<f32>, @location(1) bend: f32,
                   @builtin(instance_index) n: u32) -> Out {
    let plant = plants[n];
    let world = plant.position + (at + frame.wind.xyz * bend) * plant.size;
    return Out(frame.camera * vec4(world, 1.0), at.y);
}
@fragment fn fs_main(in: Out) -> @location(0) vec4<f32> {
    return vec4(0.1, 0.3 + 0.5 * in.shade, 0.1, 1.0);
}";

let program = renderer.add_program(gpu, RecordProgram {
    // The position, then the bend.
    vertex_buffers: vec![VertexLayout::packed(&[
        VertexFormat::Float32x3,
        VertexFormat::Float32,
    ])],
    ..RecordProgram::wgsl(PLANT, RecordVertices::Model)
})?;

let mut models = ModelBuffer::new(gpu, 16)?; // bytes per vertex
let fern = models.add(gpu, &fern_vertices, &fern_indices)?;
let bush = models.add(gpu, &bush_vertices, &bush_indices)?;

// Every frame: records 0 to 299 are ferns, the next 40 are bushes.
plants.write(gpu, &plant_records)?;
plants.set_uniform(gpu, &camera_and_wind)?;
let ranges = [fern.instances(0..300), bush.instances(300..340)];
renderer.encode(gpu, &mut encoder, &pass, &[
    RecordDraw::models(program, &plants, models.draws(&ranges)),
    RecordDraw::new(rain, &drops),
])?;
```

Put instances of the same model next to each other where the order allows it:
each range is one draw. A draw costs well under a microsecond of CPU time; the
`model_benchmark` example measures 1,000 instances of 100 models.

## Optional uploaded models and textures

The `model-assets` feature adapts quasar-assets CPU model data to the caller's
GAL. `UploadedModel` owns a replaceable GPU generation and exposes ordinary
surface draws; `UploadedTexture` provides RGBA uploads, color/normal-aware mips
and explicit sampler ownership. Applications opt into classic PBR approximation
and retain control of asset loading, posing, replacement and submission.

Imported materials preserve alpha behavior, single/double-sided policy and
mirrored winding. Existing mesh/material APIs and default face policy remain
available. See [model asset architecture](../../docs/model-assets-3d.md) for
budgets, sampler registration and command/descriptor lifetime requirements.

## Effects, crowds and composition

Clustered point/spot lights and distance fog (`set_light_clusters`,
`set_fog`), per-vertex colours (`Mesh::upload_colored`, glTF `COLOR_0`),
normal-mapped transparency (`SurfaceRenderState3D::prepare_transparent`),
one-dispatch skinned crowds (`SkinnedCrowd`), GPU particles
(`ParticleSystem`, for the effects of `quasar-particles`), projected decals (`DecalRenderer`) and screen-space
outlines with see-through fills (`OutlineRenderer`). See
[docs/effects-3d.md](../../docs/effects-3d.md).
