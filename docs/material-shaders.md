# Shaders for materials

A material can have a shader of its own: a short WGSL file in the asset folder
that changes the surface in each place, or moves its vertices. Quasar still does
the light, shadows, fog and reflections.

![Lava, a shield, jelly and a dissolving metal ball, each made with a shader](assets/material-shaders.jpg)

```wgsl
// assets/shaders/pulse.wgsl
struct Parameters {
    glow_color: vec3<f32>,
    speed: f32,
}
const defaults = Parameters(vec3<f32>(1.0, 0.4, 0.1), 2.0);
var<uniform> parameters: Parameters;

fn surface(in: SurfaceInput, out: ptr<function, Surface>) {
    let bright = 0.5 + 0.5 * sin(in.time * parameters.speed);
    out.glow = chosen_color(parameters.glow_color) * bright;
}
```

Name the file in the material, in a scene or in code, and set what should differ
from the defaults:

```json
"Material": {
  "roughness": 0.4,
  "shader": "shaders/pulse.wgsl",
  "parameters": { "speed": 5 }
}
```

<!-- sample: let world: &mut World = todo!(); -->
```rust
world.spawn((
    Mesh::default(),
    Transform::default(),
    Material::shader("shaders/pulse.wgsl")
        .with("speed", 5.0)
        .with("glow_color", [0.2, 0.6, 1.0]),
));
```

To put a shader together from blocks instead of writing it, use a
[material graph](material-graphs.md).

Shaders also work in [material files](realistic-lighting.md#material-files) and on
models. The running game reads a shader again within a second of a change.

## The surface

`surface` runs for each pixel of the thing. `out` already holds what the material
and its textures say, so a shader only sets what it wants to be different.

| Field of `out` | Meaning |
|---|---|
| `color` | Color in light, `vec3<f32>` |
| `opacity` | 1 is solid. See [Seeing through](#seeing-through) |
| `normal` | Direction the surface faces in the world, with normal map |
| `glow` | Light the surface gives off. More than 1 is brighter than white |
| `metal`, `roughness` | As in the [material](realistic-lighting.md#materials) |
| `reflectance` | How much a surface that isn't metal mirrors from straight ahead; 0.04 is usual |
| `openness` | How much light from around reaches it, from 0 to 1 |
| `transmission`, `thickness` | For glass. Set the material's `transmission` above 0 too |

Everything from `metal` on, except `opacity` and `glow`, needs a scene with
`Lighting3d`.

| Field of `in` | Meaning |
|---|---|
| `uv` | Texture coordinates |
| `position`, `own_position` | In the world, and in the mesh |
| `normal` | Without the normal map, towards the viewer |
| `toward_eye` | Direction to the camera |
| `pixel` | Position on the screen, in pixels |
| `color` | Vertex color |
| `front` | Whether this is the front of the triangle |
| `time` | Seconds of game time. Starts over every hour |

`chosen_color(c)` converts a color as you pick it on a screen into light. Use it for
colors in parameters and textures.

`discard` leaves a pixel out, also in the thing's shadow.

## Parameters

The fields of `struct Parameters` are the settings of the shader: `f32`, `i32`,
`u32`, or a vector of 2 to 4 `f32`. `const defaults` says what they are when a
material doesn't set them; without it they are 0. Bindings aren't needed.

A texture is a variable, and the material names its file:

```wgsl
var cracks: texture_2d<f32>;

fn surface(in: SurfaceInput, out: ptr<function, Surface>) {
    out.color *= chosen_color(textureSample(cracks, repeating, in.uv).rgb);
}
```

```json
"parameters": { "cracks": "textures/cracks.png" }
```

There can be up to 8. One without a file is white.

An `override` is a switch or number that is fixed when the shader is compiled:

```wgsl
override has_moss = false;
```

Each value makes another version of the shader, so use it for a few variants and not
for something that changes while the game runs.

## Moving vertices

`shape` runs for each vertex, before the thing is placed in the world. Shadows follow
it.

```wgsl
const reach = 0.1;

fn shape(in: ShapeInput, out: ptr<function, Shape>) {
    out.position += out.normal * reach * sin(in.time * 3.0 + out.position.y * 8.0);
}
```

`out` has the `position`, `normal` and `uv` of the vertex; `in` has the vertex
`color`, the `time`, and `place`, the matrix that puts the thing into the world.
Change the normal too if the shape bends much.

Set `const reach` to the furthest a vertex moves, in units of the mesh. Without it a
thing can vanish at the edge of the screen while part of it should still show.

The mesh needs enough vertices to bend. A built-in `plane` has four.

## Seeing through

A shader that sets `opacity` below 1 says so:

```wgsl
const see_through = true;
```

The thing is then drawn after the solid ones and casts no shadow. To cut holes, use
`discard` instead, which keeps the shadow and costs less.

## In the editor

- **New shader…** in the menu of the Assets panel starts from an example: `plain`,
  `lava`, `shield`, `jelly` or `dissolve`.
- The inspector and the Material panel list the parameters of the shader under it, and
  **Edit shader** opens it.
- The viewport shows the shader while you type. Mistakes are marked in their line, and
  things keep the last version that worked.

Agents and scripts have `shader.new` and `shader.check`. The second returns a shader's
parameters, or its mistake and the line.

## Without components

`quasar-render-3d` has the same shaders for your own renderer:

<!-- sample: use quasar_render_3d::*; let gpu = quasar_frame::Gpu::headless()?; let white: quasar::gal::TextureView = todo!(); let mut renderer = SurfaceRenderState3D::new(&gpu, 32, 4)?; let seconds = 0.0; let source = ""; -->
```rust
let shader = MaterialShader::new(source).map_err(|e| e.to_string())?;
let compiled = shader.compile(&gpu)?;
let material = SurfaceMaterial {
    shader: Some(compiled.with(&gpu, &[("speed", &[5.0])], &[])?),
    ..LitMaterial::textured(&white).into()
};
renderer.set_time(seconds);
```

`MaterialShader::new` needs no graphics card, so a build script or test can check your
shaders with it. Pass the same `ShaderMaterial` in `ShadowCaster::shader`, which
`SurfaceDraw3D::shadow_caster` does for you, and draw with
`mesh.reaching(shader.reach())` if the shader moves vertices.

## Limits

- Things with a shader are sent to the graphics card each frame, also when they rest.
  A few thousand are fine.
- Give things that look the same the same parameters: they are then drawn together.
  With parameters of its own, each is a draw call.
- [Bounced light](realistic-lighting.md#bounced-light) uses the material's color and
  glow, not the shader's. Add a light next to something that glows.
- With `EdgeSmoothing::Temporal`, vertices that move fast can leave a faint trail.
- Shaders are for meshes. The library's `MeshScene` doesn't take them.
