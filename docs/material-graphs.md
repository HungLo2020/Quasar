# Material graphs

A material graph is a [shader for materials](material-shaders.md) put together from
blocks instead of written in WGSL. Each block does one small thing, such as noise or
a multiplication, and wires lead from one to the next.

![The Graph panel with the blocks of mossy stone, and a ball that shows it](assets/material-graphs.jpg)

The graph is a `.shader.json` in the asset folder. A `Material` uses it like a
`.wgsl`, with the same `parameters`:

```json
"Material": {
  "shader": "shaders/mossy_stone.shader.json",
  "parameters": { "moss": 0.7 }
}
```

Quasar turns it into WGSL when it loads it. What is drawn costs the same as the
shader written by hand, and what loading adds is less than a thousandth of a second
for a graph of 100 blocks.

## Making one

Choose **New material graph…** in the menu of the Assets panel, or press **New
material graph…** in the Graph panel. Start from `plain`, `lava`, `rust` or `flag`.
Double-click the file to open it, and drop it on an object to use it.

| To | Do this |
|---|---|
| Add a block | Double-click an empty place, or press **Add block…** |
| Link blocks | Drag from the dot on the right of one to a dot on the left of another. Let go on an empty place to add a block there |
| Unlink | Drag the wire off the input |
| Change a value | Click the block. Its inputs are on the right: a value, or something to link |
| Select several | Drag a box, or click with Shift |
| Move the view | Drag with the middle or right mouse button; the wheel zooms |
| Copy, remove | Ctrl+D, Delete |

The ball shows the graph and moves with the time. Select a block and press **Show
this block** to see only what comes out of it: black is 0 and white is 1. The scene
changes with every edit too, before you save.

A block with a mistake is red, and the reason stands under the ball. Things keep
the last version that worked.

The colors of the dots say how many numbers there are: blue for one, green for two,
yellow for three, pink for four. If there are more than an input takes, a new link
takes the first ones. Choose another in the list on the right, such as
`in.position.y`.

## What comes in and out

`surface` is what the material becomes. An input that isn't linked stays as the
material says. `material.color`, `material.roughness` and the others are what the
material and its textures say, to change rather than replace them.

With `in.` come the things a shader knows about the place that is drawn:

| Name | Meaning |
|---|---|
| `in.position`, `in.own_position` | In the world, and in the mesh |
| `in.normal`, `in.toward_eye` | Directions of the surface and to the camera |
| `in.uv` | Texture coordinates |
| `in.time` | Seconds of game time |
| `in.color` | Vertex color |
| `in.pixel` | Position on the screen, in pixels |
| `in.front` | 1 on the front of a triangle, 0 on the back |

`surface.opacity` makes the thing [see-through](material-shaders.md#seeing-through).
`surface.keep` cuts holes: nothing is drawn where it is 0 or less.

**Parameters** are what each material can set for itself: numbers, colors or
pictures. They are listed when no block is selected.

**Move vertices** adds the `shape` block. Link its `position` to a moved
`in.own_position`, and set **Moves at most** to the
[furthest that a vertex goes](material-shaders.md#moving-vertices).

## A graph as a block

Press **Add an output…** to make a graph a block for others, or start from the
example `node`. Its inputs and outputs are then those of the block. To use it, put
its file in the field `graph` of **Add block…**. The courtyard example has
[patches](https://github.com/HungLo2020/Quasar/blob/main/examples/courtyard/assets/shaders/patches.shader.json),
which its mossy stone uses.

## The file

```json
{
  "parameters": {
    "moss_color": [0.3, 0.4, 0.14]
  },
  "nodes": {
    "green": {"kind": "color", "inputs": {"color": "parameters.moss_color"}},
    "spots": {"kind": "layered_noise", "inputs": {"at": "in.position", "scale": 3}},
    "mossy": {"kind": "mix", "inputs": {"a": "material.color", "b": "green", "share": "spots"}}
  },
  "surface": {
    "color": "mossy"
  }
}
```

An input is a number, a list of numbers, or the name of what is linked. `at` is where
the block is in the panel, and may be left out. The editor writes each block on a
line of its own, so changes are easy to read in version control.

Everything the panel does is an action, for agents and scripts: `graph.new`,
`graph.add`, `graph.set`, `graph.link`, `graph.setting`, `graph.remove` and others.
`graph.describe` lists the kinds of blocks with their inputs, and the mistakes.
`shader.check` checks a graph file without opening it.

## Going on in WGSL

**Write WGSL…** writes the shader that the graph becomes into a new `.wgsl`. Go on
from there if you need a loop or something that has no block. The graph and the new
file don't know about each other.

In Rust, `quasar::shader_graph`, with the feature `shader-graph`, reads and checks
graphs:

<!-- sample: use quasar::shader_graph::ShaderGraph; let text = "{}"; let mut read = |path: &str| std::fs::read_to_string(path).map_err(|e| e.to_string()); -->
```rust
let graph = ShaderGraph::parse(text)?;
let shader = graph.compile(&mut read).map_err(|all| all[0].to_string())?;
println!("{}", shader.wgsl);
```

`read` gives the text of other graphs. The result is what
[`MaterialShader::new`](material-shaders.md#without-components) takes.
