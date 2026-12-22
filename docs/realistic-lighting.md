# Realistic materials and light

One component turns a 3D scene from the classic, simpler look into one that is lit as the real world is:

```json
{ "id": "light", "components": { "Lighting3d": {} } }
```

```rust
commands.spawn(Lighting3d::default());
```

In the editor it is **Add > Realistic light**.

Now

* metal looks like metal and plastic like plastic, and polished things mirror what is around them;
* the [`Sky`](outdoor-worlds.md) lights what faces it. In its shadow things are blue at noon and orange in the evening;
* light adds up as it does in the world, and what is too bright for the screen fades to white instead of being cut off.

It is for the whole scene, on any entity. Take it out, and the scene looks as it did before and costs what it did before.
Landscapes, plants, water, block worlds, sprites, text, particles and the [`Look`](components.md#fog-bloom-and-colors)
all work with it. Colors stay what you chose: a color in the scene file is the color on the screen in even, white light.

| Field | What it does | Usual value |
|---|---|---|
| `sky_light` | how strong the soft light from all around is | 1 |
| `reflections` | how strongly things mirror what is around them | 1 |
| `occlusion` | how dark corners, creases and the places under things get, from 0 to 1. Only light from all around gets less, not that of lamps and the sun. Off when the `LookQuality` is `Low` | 1 |
| `occlusion_reach` | how far away things still darken each other this way, in units | 1 |
| `tone` | how bright light is fit to the screen: `natural` keeps colors as they are, `film` has more contrast, `soft` is flatter, `none` cuts off. A `Look` with a `tone` of its own wins | `natural` |

## Materials

`Material` says what a `Mesh` is made of. Its color and picture stay in the `Mesh`:

```json
{ "id": "kettle", "components": {
    "Transform": {},
    "Mesh": { "shape": { "model": "kettle.glb" }, "color": [1, 0.75, 0.55, 1] },
    "Material": { "metal": 1, "roughness": 0.25 } } }
```

```rust
commands.spawn((Mesh { color: GOLD, ..default() }, Material::metal(0.2), place));
commands.spawn((Mesh::default(), Material::rough(0.9), place)); // chalk, cloth, concrete
```

* `roughness` goes from 0, a mirror, to 1, chalk. Most things are between 0.3 and 0.9.
* `metal` is 1 for bare metal and 0 for all else, also for painted metal.

### Pictures

| Field | The picture shows |
|---|---|
| `normal_map` | bumps, as OpenGL and glTF have them (`normal_strength` makes them higher or lower) |
| `roughness_map` | how rough each place is; it scales `roughness`, so set that to 1 |
| `metal_map` | where there is metal; it scales `metal`, so set that to 1 |
| `occlusion_map` | where little light gets, such as gaps between boards |
| `glow_map` | where, and in which color, it glows; it scales the `emissive` of the `Mesh` |

Gray pictures work, and so do those that hold several maps at once (openness in red, roughness in green, metal in blue,
as glTF has them): name the same file in each field. `tiles` repeats all pictures across a built-in shape, so a floor of
10 by 10 meters can have `"tiles": [5, 5]`. `cutout` leaves out what is less opaque than it says: leaves, fences.

### Materials in files

A `.material.json` in the asset folder is a material that many things share, with the color and picture too:

```json
{ "texture": "oak.png", "normal_map": "oak_bumps.png", "roughness": 0.7, "tiles": [2, 2] }
```

```json
"Material": { "file": "materials/oak.material.json" }
```

Its `color` multiplies that of the mesh, its `texture` is for meshes that have none, and its `emissive` adds to theirs.
Change the file, and everything made of it changes within a second, in the running game and in the editor. In the editor,
drag the file from the assets onto an object, in the viewport or the scene tree, to make it of that. Dropped beside
everything, it is a ball to look at.

### Models

glTF models bring their materials: metal, roughness, occlusion, bumps and glow, also with `emissive_strength`. A
`Material` on the same entity changes the metal and roughness of all of the model, and the pictures it names.

### Without `Lighting3d`

Materials work there too. The scene then uses one metal and one roughness for a whole object, the average of their
pictures, and nothing is mirrored.

## Lamps

In a scene with `Lighting3d` a `Light` of the kind `point` or `spot` gets weaker with the square of the distance, and its
`intensity` is how bright it is one unit away. A candle has around 1, a lamp for a room 5 to 20. `range` is where it ends:
keep it as short as looks right, because long ranges cost more.

The camera's `ambient` is the soft light in a scene without a `Sky`. Make it dark indoors, so that lamps count.

## For your own drawing

A [part of the standard renderer](render-graph.md#a-games-own-drawing) that uses `ctx.lighting()` for the passes of
`quasar-render-3d` is lit in the new way by itself, with `ShadingModel::Realistic` for real materials. One with shaders of
its own draws light, not screen colors, while `ctx.realistic()` is there: `ctx.light(color)` converts a color that someone
chose. A part that draws its own sky returns it from `sky`, so that it lights the scene. The pieces work without the
standard renderer too: see [3D lighting and materials](lighting-3d.md#realistic-materials).
