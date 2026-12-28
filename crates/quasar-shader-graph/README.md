# quasar-shader-graph

Shaders for materials put together from nodes, for [Quasar](../../README.md). It
checks a graph and turns it into WGSL. It works without the rest of the engine,
and without a graphics card.

```rust
use quasar_shader_graph::ShaderGraph;

let graph = ShaderGraph::parse(r#"{
  "parameters": { "speed": 0.2 },
  "nodes": {
    "drift": { "kind": "multiply", "inputs": { "a": "in.time", "b": "parameters.speed" } },
    "spots": { "kind": "noise", "inputs": { "at": "in.uv", "scale": "drift" } }
  },
  "surface": { "roughness": "spots" }
}"#).unwrap();
let shader = graph.compile(&mut |path| Err(format!("no {path}"))).unwrap();
assert!(shader.wgsl.contains("out.roughness = n_spots;"));
```

```toml
quasar-shader-graph = { git = "https://github.com/HungLo2020/Quasar" }
```

The WGSL is what `MaterialShader` in `quasar-render-3d` takes. In a game,
`Material` reads a graph's file (`.shader.json`) by itself, and the editor has a
panel for it.

A mistake names the node and the input it is in, such as numbers that don't fit,
or nodes that go around in a circle. `ShaderGraph::text` writes the same graph
always the same way, one node on each line.

Guide: [Material graphs](../../docs/material-graphs.md)
