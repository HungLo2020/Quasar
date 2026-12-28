# Realistic lighting

Four components give a 3D scene the lighting of a modern game. `Material`
describes surfaces, `Lighting3d` turns on physically based light with
reflections and contact shadows, `BouncedLight` carries light from surface to
surface, and `ReflectionProbe` gives a room correct reflections. They work with
the cameras, meshes and lights from [3D rendering](rendering-3d.md) and need no
features beyond `render`.

`cargo run --release -p sunroom` shows them in one room. Keys 1 to 5 switch
bounced light, ambient occlusion, screen reflections, probes and smooth edges
on and off.

## Turning it on

Add `Lighting3d` to one entity in the scene:

```json
[
  { "id": "sky", "components": { "Sky": {} } },
  { "id": "lighting", "components": { "Lighting3d": {} } },
  {
    "id": "ball",
    "components": {
      "Transform": { "translation": [0, 1, 0] },
      "Mesh": { "shape": "sphere", "color": [0.9, 0.7, 0.3, 1] },
      "Material": { "metal": 1, "roughness": 0.25 }
    }
  }
]
```

In the editor, use **Add > Realistic light**.

| Field | Default | Meaning |
|---|---|---|
| `sky_light` | `1` | Ambient light from the sky |
| `reflections` | `1` | Reflections of the sky and of probes |
| `screen_reflections` | `1` | Reflections of what is on the screen, up to 1 |
| `occlusion` | `1` | Ambient occlusion: how dark corners and contact points get, up to 1 |
| `occlusion_reach` | `1` | How far that darkening extends, in world units |
| `tone` | `natural` | Tone mapping, as in [`Look`](rendering-3d.md) |

`0` turns an effect off. A `Look` that sets its own `tone` overrides this one.

A `Sky` (feature `sky`) gives the best result, because surfaces then reflect it and take
their ambient color from it. Without one, both come from the camera's
`ambient`.

Colors of meshes, textures and the camera stay sRGB, as without `Lighting3d`. Only
a `Light`'s `color` is now linear.

### Set light intensities again

With `Lighting3d`, point and spot lights fade with the square of the distance,
as real ones do. `intensity` is then the brightness one unit away. A candle is
about 1 and a room lamp 5 to 20. A scene lit for the default renderer will look
too dark until you raise its lamps. Keep `range` as short as looks right, since
a longer range costs more.

## Materials

`Material` goes next to a `Mesh`:

| Field | Default | Meaning |
|---|---|---|
| `metal` | `0` | 0 for plastic, wood or stone; 1 for bare metal |
| `roughness` | `0.6` | 0 is a mirror, 1 is chalk |
| `normal_map` | none | Fine surface detail, in the OpenGL (glTF) convention |
| `normal_strength` | `1` | Up to 8 |
| `roughness_map` | none | Gray image, or the green channel |
| `metal_map` | none | Gray image, or the blue channel |
| `occlusion_map` | none | Gray image, or the red channel |
| `glow_map` | none | Where the mesh's `emissive` color shows |
| `tiles` | `[1, 1]` | How often textures repeat, on built-in shapes |
| `cutout` | `0` | Pixels with alpha below this are left out, for leaves and fences |
| `transmission` | `0` | How much light goes through: 1 for [glass](#glass-and-water) |
| `thickness` | `0` | How far light goes through it, which bends what is behind |
| `refraction` | `1.5` | How strongly light is bent: 1.33 for water, 1.5 for glass, 2.4 for diamond |
| `file` | none | Read everything from a [material file](#material-files) instead |

Maps multiply the numbers. When you use a `roughness_map` or a `metal_map`, set
`roughness` or `metal` to 1 to get the values in the image. The usual combined
glTF or "ORM" image can be given for all three maps.

```rust
commands.spawn((
    Mesh { texture: "brick.png".into(), color: [1.0; 4], ..Mesh::default() },
    Material {
        normal_map: "brick_normal.png".into(),
        roughness_map: "brick_roughness.png".into(),
        roughness: 1.0,
        tiles: [2.0, 2.0],
        ..Material::default()
    },
    Transform::default(),
));
```

For plain surfaces there are `Material::metal(roughness)` and
`Material::rough(roughness)`.

Materials also work without `Lighting3d`, but only roughly. Surfaces then get
highlights and no reflections, so metal looks dull. Roughness and metal maps count
with their average value, and occlusion maps are ignored.

### Glass and water

`transmission` lets light through. The mesh's `color` tints it, and `roughness`
frosts it:

![Glass in the example Sunroom: a clear ball, a frosted pane and a green one](assets/glass.jpg)

```rust
let window = Material::glass(0.0);
let frosted = Material::glass(0.4);
let ball = Material { thickness: 1.0, ..Material::glass(0.0) };
```

`thickness` is in the units of the mesh, so 1 suits a `sphere` of any scale. Leave it
at 0 for panes, which don't bend what is behind them. Higher `refraction` also
means stronger reflections.

glTF models bring their own glass (`KHR_materials_transmission`,
`KHR_materials_volume` and `KHR_materials_ior`), without the images some have for
transmission and thickness.

Some limits:

- Glass shows what is on the screen, so things outside the picture or hidden behind
  something else are missing in it.
- For one piece of glass to show another one bent or frosted, Quasar has to copy the
  picture in between. It makes at most four copies in a frame, for the nearest
  pieces. Those farther away that overlap are clear, without bending or blur.
- A frame with glass costs one to four copies of the picture. A frame without
  any costs nothing.
- Without `Lighting3d`, glass is only see-through.

### Your own shader

`shader` names a WGSL file that changes the surface in each place, for lava, cloth in
the wind or a force field. See [Shaders for materials](material-shaders.md).

### Material files

Put a material that several objects share in a file ending in `.material.json`:

```json
{
  "color": [1, 1, 1, 1],
  "texture": "brick.png",
  "normal_map": "brick_normal.png",
  "roughness_map": "brick_roughness.png",
  "roughness": 1,
  "tiles": [2, 2]
}
```

Refer to it with `Material::file("brick.material.json")`, or
`"Material": { "file": "brick.material.json" }` in a scene. The other fields
of that component are then ignored.

A material file has the fields above plus three of the mesh's: `color`
multiplies the mesh's color, `texture` is used when the mesh has none, and
`emissive` is added. The running game reloads the file within a second of a
change. The [editor](editor.md) has a panel for material files.

### Materials on models

glTF models already come with metal, roughness and normal maps, and
`Lighting3d` uses them without a `Material`. If you add one, its `metal` and
`roughness` replace the model's, including its metal, roughness and occlusion
maps. The model's own normal and glow maps stay unless you name others.

## Bounced light

With `BouncedLight`, sunlight on a red floor tints the wall beside it, and a room
with one window is lit to its far end. Add one to a scene that has
`Lighting3d` (**Add > Bounced light** in the editor):

```json
{ "id": "bounced", "components": { "BouncedLight": { "spacing": 1.5 } } }
```

The light is stored in a grid of points and updated while the game runs, so
moving lights and opening doors work without baking.

| Field | Default | Meaning |
|---|---|---|
| `strength` | `1` | From 0, only the even light of the sky, to 1, only bounced light |
| `spacing` | `2` | Distance between grid points |
| `area` | `[0, 0, 0]` | Size of the grid's box around the entity. Zero makes the grid follow the camera |
| `wider` | `0` | Wider grids around the first one, up to 3, for large scenes |

To choose `spacing`, measure your rooms and walls. A room needs at least three
points across, and a wall should be thicker than a tenth of the spacing. Through
one half as thick, about 0.2% of the light leaks, which shows only beside a very
bright room. The grid holds up to 16,384 points; a larger `area` gets a wider
spacing to fit.

### Large scenes

Around the camera, the grid is 24 points wide: 48 units with the default spacing.
Outside it there is only the even light of the sky, also inside buildings. `wider`
adds grids with as many points twice as far apart, one around the other. With
`"wider": 2` light bounces up to 96 units away in every direction.

Far away the light has less detail, and things smaller than a quarter of the spacing
there don't count, unless they glow. Rooms still need three points across, so a small
closed room only gets dark once the camera comes closer. Each grid takes about 23 MB
of graphics memory. A frame costs the same with or without them, but it takes more
frames until all of the light is found.

### Lamps and things that glow

Up to 256 lights count, the closest ones first. Where many shine on one spot, a few
stand in for all of them, so more lamps hardly cost more. Things whose material
glows give off light too, also small ones such as a bulb. The 64 brightest get rays
of their own, which keeps their light even.

### Changes

Only part of the grid is updated each frame. Points close to a change come first,
and points with nothing near them last. In a scene with one building, the light of a
lamp is 90% there after 76 frames. When nothing changes, updating stops.

Limits:

- Meshes, unskinned models, terrain and emissive surfaces reflect light.
  Characters, plants and water receive it but don't reflect it. Block worlds
  take no part; they have [lighting of their own](block-worlds.md).
- The graphics device must support compute shaders.

## Reflections

Smooth surfaces combine three sources, from best to last:

1. **The screen.** Surfaces with a roughness below 0.5 reflect what is
   visible in the picture. This needs a perspective camera. Anything off
   screen or hidden is missing.
2. **Reflection probes.** A probe captures its surroundings from one point and
   fills in what the screen lacks.
3. **The sky.**

Place a `ReflectionProbe` in the middle of each room with smooth surfaces and
set `size` to the room's size:

```json
{
  "id": "kitchen probe",
  "components": {
    "Transform": { "translation": [0, 1.5, 0] },
    "ReflectionProbe": { "size": [6, 3, 5] }
  }
}
```

| Field | Default | Meaning |
|---|---|---|
| `size` | `[10, 4, 10]` | The box in which surfaces use this probe |
| `blend` | `0.2` | Width of the soft edge around the box. Keep it thinner than the walls |
| `strength` | `1` | From 0, only the sky's reflection, to 1, only the probe's |
| `refresh` | `changes` | `once`; `changes`, when lights or meshes in the box change; or `always`, for rooms where characters should be reflected |

A probe draws the scene again for each of its six sides, one side per frame, so
a refresh takes six frames. Probes see
solid objects and the sky, but no glass, water, sprites or particles. The eight
nearest probes are used; where boxes overlap, the smaller one wins.

## Making it faster

- Shorten the `range` of lamps, and turn off `shadows` for those that move all
  the time or are surrounded by things that do ([Shadows](rendering-3d.md#shadows)).
- Set `screen_reflections` or `occlusion` to `0`, or raise `BouncedLight`'s
  `spacing`.
- Draw fewer pixels with [`RenderScale`](rendering-3d.md#render-scale).
- Offer `LookQuality` as a graphics option. `Medium` makes ambient occlusion,
  screen reflections and bounced light cheaper, and `Low` turns them off.

[Profiling](profiling.md) shows how to see the GPU time of each of these.

Without the ECS, the same techniques are in the
[3D rendering library](render-3d-library.md#realistic-light).
