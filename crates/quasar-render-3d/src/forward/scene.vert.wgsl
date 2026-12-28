// The meshes of a `MeshScene`. After `vertices.wgsl` and `Instance` of
// `surface.vert.wgsl`; the fragment shaders are the same as there.
@group(0) @binding(7) var<storage, read> instances: array<Instance>;
// Which instances the view shows, by batch.
@group(1) @binding(0) var<storage, read> shown: array<u32>;
@group(1) @binding(1) var<uniform> view_projection: mat4x4<f32>;
// x: the first one of this batch
@group(1) @binding(2) var<uniform> first: vec4<u32>;

struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) world_position: vec3<f32>,
    // Not normalized.
    @location(2) world_normal: vec3<f32>,
    @location(3) color: vec4<f32>,
    @location(7) @interpolate(flat) instance: u32,
}

@vertex
fn main(@builtin(instance_index) instance: u32, @builtin(vertex_index) index: u32) -> VertexOutput {
    let item = shown[first.x + instance];
    let model = instances[item].model;
    let vertex = vertices[index + u32(instances[item].extra.x)];
    let world = model * vertex.position;
    var out: VertexOutput;
    out.position = view_projection * world;
    out.uv = vertex.uv.xy;
    out.world_position = world.xyz;
    out.world_normal = normal_matrix(model) * vertex.normal.xyz;
    out.color = vertex_color(vertex.uv);
    out.instance = item;
    return out;
}
