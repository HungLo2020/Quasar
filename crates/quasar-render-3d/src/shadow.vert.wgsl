// Meshes into shadow maps. After `vertices.wgsl`.
struct Instance {
    view_projection: mat4x4<f32>,
    model: mat4x4<f32>,
    // x: alpha cutoff, y: opacity, z: first vertex of the mesh in the bound
    // buffer
    alpha: vec4<f32>,
}

@group(0) @binding(7) var<storage, read> instances: array<Instance>;

struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(7) @interpolate(flat) instance: u32,
}

@vertex
fn main(@builtin(instance_index) instance: u32, @builtin(vertex_index) index: u32) -> VertexOutput {
    let item = batch.x + instance;
    let draw = instances[item];
    let vertex = vertices[index + u32(draw.alpha.z)];
    var out: VertexOutput;
    out.position = draw.view_projection * draw.model * vertex.position;
    out.uv = vertex.uv.xy;
    out.instance = item;
    return out;
}
