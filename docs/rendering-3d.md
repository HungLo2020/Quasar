# 3D rendering

A 3D scene in Quasar needs a camera, some meshes and usually a light. You
place them as components, in code or in scene files, and the standard renderer
draws them. This page covers those components, animated models, shadows, fog,
bloom and color.

For reflections, normal maps and bounced light, see
[Realistic lighting](realistic-lighting.md). To draw 3D without the ECS, use
the [3D rendering library](render-3d-library.md).

## Setup

Turn on the `render` feature of `quasar`, then add the renderer and the folder
that holds your files:

```rust
app.insert_resource(AssetRoot::folder("assets"));
app.add_plugins(StandardRenderPlugin::default());
```

Keep this order. The plugin takes the asset folder when it is added, and uses
`assets` in the working directory if there is none yet.

`run_windowed` opens the window; [Getting started](getting-started.md) has a
complete `main`. This system puts a lit cube on a floor:

```rust
fn scene(mut commands: Commands) {
    commands.spawn((
        Camera::default(),
        Transform::from_xyz(2.0, 2.5, 5.0).looking_at(Vec3::new(0.0, 0.5, 0.0)),
    ));
    commands.spawn((
        Light::default(),
        Transform::from_xyz(3.0, 5.0, 2.0).looking_at(Vec3::ZERO), // a sun: only the direction matters
    ));
    commands.spawn((
        Mesh { color: [0.9, 0.35, 0.25, 1.0], ..Mesh::default() },
        Transform::from_xyz(0.0, 0.5, 0.0),
    ));
    commands.spawn((
        Mesh { shape: Shape::Plane, ..Mesh::default() },
        Transform::default().with_scale(Vec3::new(20.0, 1.0, 20.0)),
    ));
}
app.add_systems(Startup, scene);
```

Everything you want to see needs a `Transform`. A mesh, camera or light without
one is skipped without a warning.

The coordinate system is right-handed with +Y up. Cameras, directional lights
and spotlights all point along their own -Z axis.

Some components need extra features of `quasar`:

| Feature | Adds |
|---|---|
| `sky` | `Sky`, `DayTime`, `Atmosphere` ([Outdoor worlds](outdoor-worlds.md)) |
| `terrain` | `Terrain`, `Foliage` ([Outdoor worlds](outdoor-worlds.md)) |
| `water` | `Water` ([Outdoor worlds](outdoor-worlds.md)) |
| `particles` | `Particles` ([Particles](particles.md)) |
| `voxel-world` | `VoxelWorld` ([Block worlds](block-worlds.md)) |
| `tilemap`, `lights-2d` | `TileMap`, `Lighting2d` ([Tile worlds](tile-worlds.md)) |

## Camera

```json
{
  "id": "camera",
  "components": {
    "Transform": { "translation": [0, 2, 6] },
    "Camera": {
      "projection": { "kind": "perspective", "fov_y": 60, "near": 0.1, "far": 500 },
      "clear_color": [0.5, 0.75, 0.95, 1],
      "ambient": [0.3, 0.32, 0.36]
    }
  }
}
```

`fov_y` is the vertical field of view in degrees. `ambient` is the light that
reaches every surface from all sides. If the scene has a `Sky`, the sky
supplies the background and the ambient light, and the camera's two fields are
ignored.

For an orthographic view, use `Camera::orthographic(height)` or
`{"kind": "orthographic", "height": 10, "near": 0, "far": 1000}`. `height` is
the number of world units between the top and bottom of the window.

The window shows one camera: of those with `active` set, the one with the
lowest `order`. Switch views by changing `active`. Cameras with a
[`CameraPicture`](#cameras-that-draw-into-a-picture) are left out. A scene without a camera is
drawn from a default position looking at the origin.

`Camera::ray` turns a point in the window into a ray, for picking what is under
the mouse:

```rust
fn look_under_mouse(
    input: Res<Input>,
    window: Res<WindowSize>,
    cameras: Query<(&Camera, &GlobalTransform)>,
) {
    let Some((x, y)) = input.0.cursor_physical() else { return };
    let size = [window.width as f32, window.height as f32];
    for (camera, place) in &cameras {
        let (origin, direction) = camera.ray(place, [x as f32, y as f32], size);
        println!("from {origin} toward {direction}");
    }
}
```

Cast the ray against colliders with [physics](physics.md).

### Cameras that draw into a picture

Security screens, mirrors, a map from above or a portrait in a menu show what another
camera sees. Give that camera a `CameraPicture`, and name the picture where a file would
be, with `camera:` before its name:

```json
[
  {
    "id": "gate_camera",
    "components": {
      "Transform": { "translation": [0, 4, 9] },
      "Camera": {},
      "CameraPicture": {
        "name": "gate",
        "size": [320, 180],
        "refresh": { "kind": "times", "per_second": 10 }
      }
    }
  },
  {
    "id": "screen",
    "components": {
      "Transform": { "translation": [3, 1.5, 0], "scale": [1.6, 0.9, 1] },
      "Mesh": { "shape": "quad", "texture": "camera:gate", "color": [1, 1, 1, 1], "unlit": true }
    }
  }
]
```

| Field | Default | |
|---|---|---|
| `name` | empty | What follows `camera:` where the picture is shown. If two cameras in one level share it, the lowest entity index draws it and the renderer reports a problem |
| `size` | `[512, 512]` | Width and height in pixels, each from 1 to 8192, or less if the graphics card can't do that |
| `refresh` | `always` | When it is drawn: `always` is every frame, `times` is about `per_second` times in a second of the game's time, and `asked` is once, then again after `draw_again()` |
| `shadows` | `true` | Whether things cast shadows in it |
| `without` | none | [Parts of the renderer](render-graph.md#how-a-frame-is-drawn) to leave out, such as `["particles", "water"]` |

These show a picture: `texture` of a `Mesh` or material file, `glow_map` of a
`Material`, `image` of a `Sprite`, and [pictures in the UI](game-ui.md). The other maps
of a `Material`, tile sets and models can't. With `Lighting3d`, use a black mesh with
`emissive` `[1, 1, 1]` and the picture as its `glow_map`, so that the screen gives off its own
light. A rear-view mirror is a camera that looks back, shown on a `Sprite` with `flip_x`.

A portrait that only changes with the equipment is drawn when you ask for it:

```rust
fn equipped(mut portraits: Query<&mut CameraPicture>) {
    for mut portrait in &mut portraits {
        portrait.draw_again();
    }
}
```

With `times` and `asked` too, a new picture is drawn in each frame until everything in it
has loaded, and at least twice. What `without` leaves out doesn't count.

While the camera's `active` is off, its picture stays as it is. A picture is empty (black
on a mesh, see-through on a sprite and in the UI) until its camera draws for the first
time, and again when its size changes, another camera takes over the name or you come back
from another level. So a camera that starts switched off shows nothing. Each level can
have its own camera with the same name; the one in the level on the screen counts.

In the UI, a picture without a size of its own uses `CameraPicture::pixels()` (the requested
size clamped to 1–8192 each way), and 64 by 64 when no camera supplies that name. Headless
layout cannot know a graphics device's smaller limit. If a device clamps the output further,
set the UI display size explicitly when exact pixel dimensions or aspect matter.

Each picture draws the scene once more, so small ones that are refreshed a few times a
second cost the least; the engine doesn't limit them by itself. `shadows` off, a small `far`
on the `Camera` and `without` save more. The [GPU times](profiling.md) list each as
`camera NAME`. A picture keeps its memory until its camera is gone, also while that is off.

Your own code finds the cameras whose pictures can be shown now with the system parameter
`PictureCameras`.

What a picture doesn't have:

- It shows the level of the window's camera, and only terrain and blocks that are loaded
  around that one. A `VoxelViewer` on the picture's camera loads blocks there too.
- Ambient occlusion, reflections of the screen and temporal smoothing are left out, and
  glass doesn't blur what is behind it.
- A camera that sees its own screen shows the picture before it.

The courtyard example has such a screen beside its gate.

### Third-person camera

`ChaseCamera` keeps a camera near a character or anything else that moves, and
in front of walls. It needs `physics-3d`. Put the camera below the character,
and set `turn` for a view that the player turns with the mouse:

```json
{
  "id": "view",
  "parent": "player",
  "components": {
    "Camera": {},
    "ChaseCamera": { "turn": 0, "distance": 4, "look_up": 0.7, "side": 0.5 }
  }
}
```

```rust
use quasar::components::ChaseCamera;

fn look(input: Res<Input>, mut views: Query<&mut ChaseCamera>, mut players: Query<&mut Character>) {
    let (x, y) = input.0.relative_motion();
    for mut view in &mut views {
        view.look_around(x as f32 * -0.15, y as f32 * -0.15);
        // W walks where the camera looks.
        let ahead = Quat::from_rotation_y(view.turn.unwrap_or(0.0).to_radians()) * Vec3::NEG_Z;
        for mut character in &mut players {
            character.walk = if input.0.held(Key::KeyW) { ahead * 5.0 } else { Vec3::ZERO };
        }
    }
}
```

| Field | Default | |
|---|---|---|
| `turn` | none | Where it looks, in degrees: 0 is along -Z, more is to the left. Without it, the camera stays behind what it follows, as for [vehicles](vehicles.md#chase-camera) |
| `tilt` | 0 | How far up it looks, in degrees. Below 0 it looks down |
| `distance` | 7 | How far away it is |
| `look_up` | 1 | How far above the middle of the character it looks |
| `side` | 0 | How far to the right it is, to look over a shoulder |
| `height` | 2.8 | How far above it is. Not used with a `turn` |
| `speed` | 5 | How quickly it comes after. Higher is stiffer |

While the character sits on a `Seat`, what it rides isn't in the camera's way.

## Meshes

`shape` is one of the built-in shapes, or a model file:

| Shape | Size at scale 1 |
|---|---|
| `cube` (default) | 1 x 1 x 1 |
| `sphere` | Diameter 1 |
| `cylinder` | Diameter 1, height 1 along Y |
| `plane` | 1 x 1 in X and Z, facing +Y |
| `quad` | 1 x 1 in X and Y, facing +Z |
| `{"model": "ship.glb"}` | The model's own size |

| Field | Default | Meaning |
|---|---|---|
| `color` | `[0.8, 0.8, 0.8, 1]` | RGBA, multiplied with the texture. Set it to white to see a texture unchanged |
| `texture` | none | An image under the asset folder |
| `emissive` | `[0, 0, 0]` | Light the surface gives off. Values above 1 bloom |
| `unlit` | `false` | Draw at full color, ignoring lights |
| `shadows` | `true` | Cast and receive shadows |
| `layer` | `0` | Draws a transparent mesh over those on lower layers |

Colors are sRGB values from 0 to 1, as in a color picker: 0.5 is the middle gray
128. There is no conversion to do.

An alpha below 1 in `color` makes a built-in shape transparent. Only the side
toward the camera is drawn, or the inside if the camera is in it. For glass that bends and blurs what is behind it, use
a [`Material`](realistic-lighting.md#glass-and-water).

Transparent things cast no shadow. They are drawn from far to near, each one as a
whole, by the distance of its middle. Where that goes wrong, for example for a
small thing on a large pane, set `layer`: a higher one is drawn later.
Where two panes cross, both show, but one is on top on both sides of the crossing.
Split one of them there if that matters.

PNG textures always work, and so do KTX2 files with BC1, BC3, BC4, BC5 or BC7, which
[cooking](cooking.md) makes of your PNGs. JPEG, WebP, GIF and BMP need the `jpeg`, `webp`,
`gif` and `bmp` features.

To give a surface metal, roughness or a normal map, add a
[`Material`](realistic-lighting.md#materials).

### Hiding things

Add `Hidden` to an entity, and neither it nor anything below it is drawn. It still
moves, collides and makes sounds. Remove the component to show it again:

<!-- sample: let saddle = Entity::PLACEHOLDER; -->
```rust
commands.entity(saddle).insert(Hidden {});
commands.entity(saddle).remove::<Hidden>();
```

This works for everything with a place in the world: models, sprites, text,
lights, particles, plants, blocks and tiles. Parts of the UI have
[`UiPlace::hidden`](game-ui.md#placing-things-on-the-screen).

## Models

Point `shape` at a `.glb` or `.gltf` file under the asset folder:

```rust
commands.spawn((
    Mesh { shape: Shape::Model("fox.glb".into()), ..Mesh::default() },
    Animation { clip: "Walk".into(), ..Animation::default() },
    Transform::default(),
));
```

A model keeps the materials in its file. `color` on the `Mesh` tints all of
them, and `unlit` works as usual, but `texture` and `emissive` have no effect
on models. Use a `Material` to replace a model's surface.

`Animation` plays a clip of the model. [Animation](animation.md) covers
changing clips, fading, state machines and putting things in a character's hand.

glTF models face +Z, while Quasar's forward direction is -Z. If a character
walks backwards, put the model on a child entity turned by 180° around Y.

Morph targets, line and point primitives, extra UV sets and
[extensions that Quasar doesn't read](render-3d-library.md#extensions-of-gltf) are left
out, with a warning on the console. Joints are limited to four per vertex, so export
characters with that setting.

### Detailed models far away

A figure with 40,000 triangles that is as tall as your thumb looks the same with
2,000. When a model loads, Quasar makes simpler versions of its parts, each with half
the triangles of the one before, and draws the simplest one that nobody can tell from
the whole model. You don't have to do anything for that.

![One figure with 41,548, 5,300, 1,432 and 788 triangles. Each triangle has a shade of its own here](assets/model-levels.jpg)

`MeshDetail` says how many pixels a shape may be off. The default is 1. A graphics
option for slow computers can allow more, and 0 always draws every triangle:

```rust
use quasar::components::MeshDetail;

app.insert_resource(MeshDetail(2.0));
```

- It works for characters with bones, for shadows and for plants made from models.
- Parts with fewer than 256 triangles stay as they are.
- Edges where two materials meet are kept, so that no gaps open there. A model cut into
  many small materials therefore gains less.
- Loading takes longer: 60 ms for a figure with 40,000 triangles. The simpler versions
  together have as many triangles as the whole model, but share its points: 0.5 MB for that figure.
- A game that draws nothing, such as a dedicated server, doesn't make them.

If you have simpler models that were made by hand, name them in a
[`.model.json` file](animation.md#clips-of-another-model), the finest first:

```json
{
  "model": "trees/oak.glb",
  "detail": {
    "models": [
      { "model": "trees/oak_far.glb", "below": 0.15 },
      { "model": "trees/oak_card.glb", "below": 0.04 }
    ]
  }
}
```

`below` is the part of the picture's height: `oak_far.glb` is drawn once the oak fills
less than 15% of it. Clips play on it if it has clips of the same names, which it can also
[take from the first one](animation.md#clips-of-another-model). `"automatic": false` in
`detail` turns off the versions that Quasar makes, for a model where they look wrong.

### Thousands of things

Meshes that rest stay on the graphics card. The processor works only on what changes,
and the graphics card finds out what the camera sees, what is hidden behind other
things, and how detailed each model has to be. You don't have to do anything for that:
a thing begins to rest when it is new, or when it has not changed for 20 frames.

| Things in the scene | Processor time for a frame before | now |
|---|---|---|
| 1,000 | 3.5 ms | 0.4 ms |
| 10,000, of which 100 move | 39 ms | 1.3 ms |
| 100,000 | didn't work | 3.7 ms |

- These are drawn as before, one by one: what is see-through, models with bones, and models
  with [far models of their own](#detailed-models-far-away).
- Things with the same mesh and pictures are drawn at once, also in different colors.
  A hundred thousand rocks from ten models are cheap; as many different models are not.
- A picture still takes time for each pixel and each triangle that is shown.
- A graphics card without compute shaders leaves the choice to the processor.

## Lights

```json
{
  "id": "sun",
  "components": {
    "Transform": { "rotation": [-0.42, 0, 0, 0.91] },
    "Light": { "kind": "directional" }
  }
},
{
  "id": "lamp",
  "components": {
    "Transform": { "translation": [0, 3, 0] },
    "Light": { "kind": "point", "color": [1, 0.8, 0.5], "intensity": 2, "range": 8 }
  }
}
```

In a scene file, `rotation` is a quaternion, `[x, y, z, w]`. The one above points
the sun 50° down. Without a rotation, a sun shines horizontally along -Z. It is
easiest to turn lights in the [editor](editor.md), or in code with `looking_at`.

| Field | Default | Meaning |
|---|---|---|
| `kind` | `directional` | `directional` (a sun), `point` or `spot` |
| `color` | `[1, 0.97, 0.92]` | RGB |
| `intensity` | `1` | Multiplies the color |
| `range` | `10` | How far point and spot lights reach |
| `angle` | `45` | Full angle of a spot's cone, in degrees |
| `shadows` | `true` | Whether the light casts shadows |
| `shadow_distance` | `60` | How far from the camera a sun's shadows are drawn |
| `shadow_detail` | `1` | How [sharp](#shadows) a lamp's shadows are, compared with others that light as much of the picture |

A scene with no lights and no `Sky` gets a default sun. At most 128 lights are
drawn: suns first, then those nearest to the camera.

## Shadows

Lights cast shadows unless you set `shadows` to `false`. A town with a hundred
lamps can have them all: their shadow maps share one texture, and a map is only
drawn again when its lamp or something in its light moves.

![The Courtyard at night with 30 lanterns, all with shadows](assets/many-shadows.jpg)

How sharp a lamp's shadows are depends on how much of the picture it lights, so
near lamps get more pixels than distant ones. Set `shadow_detail` to change that
for a single lamp, for example 2 for the one over the table where people play cards.

`ShadowQuality` sets the limits for all lights together. It is a good choice for
a game's graphics options:

```rust
use quasar::components::ShadowQuality;

app.insert_resource(ShadowQuality { size: 1024, memory: 32 });
```

| Field | Default | Meaning |
|---|---|---|
| `size` | `2048` | Width of the largest maps in pixels, from 512 to 4096. A sun has three of them, a spotlight one map, a point light six |
| `memory` | `96` | Graphics memory for all maps, in MB. It is only taken when lights need it |

If the memory is too small, shadows get coarser, distant ones first. Only when they
can't get any coarser do the least important lamps lose theirs.

When shadows are slow or blurry:

- Shorten the `range` of lamps. Fewer things are in their light, and the same
  pixels cover less ground.
- Lower a sun's `shadow_distance` if its shadows look blurry.
- Turn `shadows` off for lamps next to which everything moves all the time,
  such as one that hangs in a crowd. A spotlight costs a sixth of a point light.

## Fog, bloom and color

`Look` changes the finished picture. This one adds haze, bloom and slightly
richer color to the whole scene:

```json
{
  "id": "look",
  "components": {
    "Look": {
      "tone": "film",
      "bloom": 0.4,
      "saturation": 1.1,
      "fog": { "color": [0.6, 0.7, 0.8], "start": 20, "end": 120 }
    }
  }
}
```

| Field | Default | Meaning |
|---|---|---|
| `exposure` | `1` | Brightness before tone mapping; `0` is black |
| `tone` | `none` | How bright colors are fitted to the screen: `none`, `natural`, `soft` or `film` |
| `bloom` | `0` | Strength of the glow around bright areas |
| `bloom_from` | `1` | Brightness at which bloom starts |
| `bloom_reach` | `5` | Width of the glow, 1 to 8 |
| `saturation`, `contrast` | `1` | |
| `tint` | `[1, 1, 1]` | Multiplies the picture |
| `vignette` | `0` | Darkens the corners |
| `ambient` | `[1, 1, 1]` | Multiplies the ambient light |
| `sun_rays` | `0` | Visible rays from the first directional light |
| `outline` | `0` | Width in pixels of lines around objects, up to 4 |
| `outline_color` | nearly black | Color of those lines |

`fog` has its own fields:

| Field | Default | Meaning |
|---|---|---|
| `color` | `[0.6, 0.65, 0.7]` | |
| `start`, `end` | `0`, `0` | Distance where fog begins and where it hides everything. `end: 0` turns distance fog off |
| `ground` | `0` | Density of a layer of ground fog, per unit |
| `ground_height` | `0` | World height of that layer |
| `ground_falloff` | `0.3` | How quickly it thins out above |
| `glow` | `0` | How strongly lights show in the fog; `1` is natural |

### Areas with their own look

Give a `Look` an `area` to limit it to a box around its entity, such as a cave
or a swamp. The picture changes over as the camera crosses the edge, across
`blend` units (2 by default):

```json
{
  "id": "cave look",
  "components": {
    "Transform": { "translation": [40, 0, 0] },
    "Look": { "area": [30, 10, 30], "blend": 4, "exposure": 0.6, "ambient": [0.2, 0.2, 0.3] }
  }
}
```

Inside the box, this look replaces the scene's look entirely, so repeat the
fields you want to keep. Where areas overlap, the higher `priority` wins.

### Quality setting

`LookQuality` is a resource you can connect to a graphics option:

| Value | Effect |
|---|---|
| `High` (default) | Everything |
| `Medium` | No sun rays, narrower bloom, cheaper ambient occlusion and reflections |
| `Low` | Fog and color only. Also turns off ambient occlusion, screen reflections and bounced light |

```rust
app.insert_resource(LookQuality::Medium);
```

## Smooth edges

The `EdgeSmoothing` resource removes jagged edges before the UI is drawn:

| Value | Effect |
|---|---|
| `Auto` (default) | `On` in scenes with [`Lighting3d`](realistic-lighting.md), otherwise `Off` |
| `Off` | Nothing. For pixel art |
| `On` | One pass over the finished picture. Cheap, but wires, leaves and grass still shimmer |
| `Temporal` | Adds up the last frames, each drawn a fraction of a pixel off. Thin and distant things come out whole and calm |

```rust
app.insert_resource(EdgeSmoothing::Temporal);
```

![The same grass with no smoothing, with On and with Temporal](assets/smooth-edges.png)

`Temporal` follows models, their bones, and moving block grids as they move.
What it can't follow it draws from fewer frames, which looks a little softer:

- Transparent things, particles and sprites have no motion of their own. Fast
  ones can leave a faint trail.
- Grass and leaves that sway in the wind count as standing still.
- After the camera jumps, the first frames are as jagged as without it.

It costs one pass over the picture, memory for two more pictures of the
window's size, and a second, cheap drawing of what moves by itself. A picture
for a [saved game](render-graph.md#taking-screenshots) is a single frame, so it
gets `On` instead. [Shader packs](render-graph.md#shader-packs) do their own
smoothing, so they ignore it.

## Render scale

Most of the time that a 3D scene takes on the graphics card goes to its
pixels. `RenderScale` draws the scene with fewer of them and enlarges it to
the window. The UI is still drawn at full size, so text stays sharp:

```rust
app.insert_resource(EdgeSmoothing::Temporal)
    .insert_resource(RenderScale(0.67));
```

The number is for each side: at `0.5` the scene has a quarter of the pixels.
It can go from `0.25` to `2.0`. Above `1.0` the scene gets more pixels than
the window shows, which is slow and the best smoothing there is.

Use it together with `EdgeSmoothing::Temporal`. Below `1.0`, that finds the
missing details in the last frames, and a scene that stands still looks nearly
as it does at full size. With the other settings, the picture is only enlarged:

![Half the pixels per side, with On and with Temporal](assets/render-scale.png)

Both are resources, so a settings screen can change them while the game runs.
[Shader packs](render-graph.md#shader-packs) ignore the scale.

## Text in the world

For a sign or a name above a door, use the [`Text`
component](text.md#text-in-the-world). For text on the screen, use the [game
UI](game-ui.md).

## Going further

- [The renderer](render-graph.md): add your own passes, run shader packs, take
  screenshots, turn off vertical sync.
- [Profiling](profiling.md): find out what a frame spends its time on.
