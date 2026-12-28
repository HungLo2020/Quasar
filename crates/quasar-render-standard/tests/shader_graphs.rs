//! Shaders made of nodes: they are ones that the graphics card takes, and look
//! like the same thing written by hand.
use quasar_components::render::{Camera, Light, Mesh, Shape};
use quasar_components::{AssetRoot, Lighting3d, Material, Transform};
use quasar_frame::{Gpu, OffscreenTarget};
use quasar_render_3d::MaterialShader;
use quasar_render_graph::runtime::{Extracted, RenderSetup};
use quasar_render_standard::StandardRenderPlugin;
use quasar_runtime::Extract;
use quasar_runtime::prelude::*;
use quasar_shader_graph::{
    Input, KINDS, Node, Setting, ShaderGraph, WhereLinked, Width, source_of,
};

const BY_HAND: &str = "struct Parameters { edge_color: vec3<f32>, wide: f32 }
const defaults = Parameters(vec3<f32>(0.1, 0.5, 1.0), 6.0);
var<uniform> parameters: Parameters;
var spots: texture_2d<f32>;
const reach = 0.3;
fn shape(in: ShapeInput, out: ptr<function, Shape>) {
    out.position += out.normal * (0.5 + 0.5 * sin(out.position.y * 6.2831853)) * 0.3;
}
fn surface(in: SurfaceInput, out: ptr<function, Surface>) {
    let picture = textureSample(spots, repeating, in.uv * vec2<f32>(3.0, 2.0)).rgb;
    let squares = floor(in.uv * parameters.wide);
    let dark = fract((squares.x + squares.y) * 0.5) * 2.0;
    out.color = mix(chosen_color(picture), out.color, dark);
    out.roughness = mix(0.2, 0.9, dark);
    out.metal = 1.0 - dark;
    let rim = pow(1.0 - clamp(dot(out.normal, in.toward_eye), 0.0, 1.0), 2.0);
    out.glow = chosen_color(parameters.edge_color) * rim;
    if in.own_position.x > 0.8 { discard; }
}
";

const OF_NODES: &str = r#"{
  "parameters": {"edge_color": [0.1, 0.5, 1], "spots": "picture", "wide": 6},
  "nodes": {
    "squares": {"kind": "checker", "inputs": {"scale": "parameters.wide"}},
    "place": {"kind": "tile", "inputs": {"times": [3, 2]}},
    "photo": {"kind": "picture", "inputs": {"picture": "parameters.spots", "at": "place"}},
    "light": {"kind": "color", "inputs": {"color": "photo.color"}},
    "both": {"kind": "mix", "inputs": {"a": "light", "b": "material.color", "share": "squares"}},
    "rough": {"kind": "rescale", "inputs": {"value": "squares", "low": 0.2, "high": 0.9}},
    "bare": {"kind": "one_minus", "inputs": {"value": "squares"}},
    "rim": {"kind": "rim", "inputs": {"sharpness": 2}},
    "edge": {"kind": "color", "inputs": {"color": "parameters.edge_color"}},
    "glow": {"kind": "multiply", "inputs": {"a": "edge", "b": "rim"}},
    "left": {"kind": "subtract", "inputs": {"a": 0.8, "b": "in.own_position.x"}},
    "waves": {"kind": "wave", "inputs": {"value": "in.own_position.y"}},
    "high": {"kind": "multiply", "inputs": {"a": "waves", "b": 0.3}},
    "out": {"kind": "multiply", "inputs": {"a": "in.own_normal", "b": "high"}},
    "moved": {"kind": "add", "inputs": {"a": "in.own_position", "b": "out"}}
  },
  "surface": {
    "color": "both", "roughness": "rough", "metal": "bare", "glow": "glow", "keep": "left"
  },
  "shape": {"position": "moved"},
  "reach": 0.3
}"#;

/// A lit ball with the shader at `path`.
fn picture(folder: &std::path::Path, path: &str) -> Vec<u8> {
    let mut app = App::new();
    app.insert_resource(AssetRoot::folder(folder));
    app.add_plugins(StandardRenderPlugin::default());
    let world = app.world_mut();
    world.spawn((Camera::default(), Transform::from_xyz(0.0, 0.0, 3.0)));
    world.spawn((Light::default(), Transform::from_xyz(2.0, 3.0, 4.0)));
    world.spawn(Lighting3d::default());
    let mesh = Mesh {
        shape: Shape::Sphere,
        color: [0.9, 0.5, 0.2, 1.0],
        ..Mesh::default()
    };
    let material = Material::shader(path).with("spots", "spots.png");
    world.spawn((mesh, Transform::default(), material));
    let gpu = Gpu::headless().unwrap();
    let setup = world.resource::<RenderSetup>().clone();
    let mut composer = setup.build(&gpu).unwrap();
    let target = OffscreenTarget::new(&gpu, 160, 160).unwrap();
    quasar_components::propagate_transforms(world);
    world.insert_resource(Extracted::default());
    world.run_schedule(Extract);
    let snapshot = std::mem::take(&mut world.resource_mut::<Extracted>().0);
    let report = composer.render_offscreen(&gpu, &target, &snapshot.view());
    let rgba = report.unwrap().rgba;
    assert_eq!(composer.problems().collect::<Vec<_>>(), [""; 0]);
    rgba
}

#[test]
#[ignore = "requires Vulkan"]
fn a_graph_looks_like_the_same_shader_written_by_hand() {
    let folder = tempfile::tempdir().unwrap();
    let write = |name: &str, text: &str| std::fs::write(folder.path().join(name), text).unwrap();
    write("a.wgsl", BY_HAND);
    write("b.shader.json", OF_NODES);
    write(
        "plain.wgsl",
        "var spots: texture_2d<f32>;\nfn surface(in: SurfaceInput, out: ptr<function, Surface>) {}",
    );
    let spots: Vec<u8> = (0..16)
        .flat_map(|i| [i * 16, 255 - i * 16, 80, 255])
        .collect();
    let spots = quasar_frame::Image::new(4, 4, spots).unwrap();
    spots.write_png(folder.path().join("spots.png")).unwrap();
    let [by_hand, of_nodes, plain] =
        ["a.wgsl", "b.shader.json", "plain.wgsl"].map(|path| picture(folder.path(), path));
    let far = |a: &[u8], b: &[u8]| {
        let all = a.iter().zip(b).map(|(a, b)| a.abs_diff(*b));
        (all.clone().max().unwrap(), all.filter(|d| *d > 2).count())
    };
    assert!(far(&by_hand, &plain).1 > 4_000);
    let (most, count) = far(&by_hand, &of_nodes);
    // Rounding may fall to another side in a pixel at an edge.
    assert!(count < 40, "{count} differ, by {most} at most");
}

#[test]
fn every_kind_of_node_is_wgsl() {
    let ends = [WhereLinked::Surface, WhereLinked::Shape];
    for (kind, written) in KINDS.iter().flat_map(|k| [(k, false), (k, true)]) {
        for at in ends {
            if kind.only_surface && at == WhereLinked::Shape {
                continue;
            }
            let mut node = Node::new(kind.name);
            for (i, port) in kind.inputs.iter().enumerate() {
                // A number that is written down works as one that is linked.
                if written && port.width != Width::Picture {
                    let count = match port.width {
                        Width::Is(n) => usize::from(n),
                        _ => 3,
                    };
                    let numbers = (0..count)
                        .map(|k| (1 + i * 4 + k) as f32 / 32.0)
                        .collect::<Vec<_>>();
                    let numbers = match numbers[..] {
                        [one] => Input::Number(one),
                        _ => Input::Numbers(numbers),
                    };
                    node = node.with(port.name, numbers);
                    continue;
                }
                let input = match port.width {
                    Width::Picture => "parameters.map",
                    Width::Is(1) => "in.time",
                    Width::Is(2) => "in.uv",
                    _ => "in.position",
                };
                node = node.with(port.name, input);
            }
            let mut graph = ShaderGraph::default();
            graph.parameters.insert("map".into(), Setting::PICTURE);
            graph.nodes.insert("it".into(), node);
            let wide = match kind.width {
                Width::Is(1) => "it",
                _ => "it.x",
            };
            graph.nodes.insert(
                "all".into(),
                Node::new("vector3").with("x", wide).with("y", 1.0),
            );
            match at {
                WhereLinked::Surface => graph.surface.insert("glow".into(), "all".into()),
                WhereLinked::Shape => graph.shape.insert("position".into(), "all".into()),
            };
            let text = graph.text();
            let wgsl = source_of("a.shader.json", &mut |_| Ok(text.clone()));
            let wgsl = wgsl.unwrap_or_else(|e| panic!("{}: {e}", kind.name));
            let shader = MaterialShader::new(&wgsl);
            shader.unwrap_or_else(|e| panic!("{}: {e}\n{wgsl}", kind.name));
        }
    }
}
