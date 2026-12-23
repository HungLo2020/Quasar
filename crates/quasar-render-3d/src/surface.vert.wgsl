// Lit meshes. After `vertices.wgsl`; the fragment shader is
// `surface_body.frag.wgsl` or a caller's program.
struct Instance {
    view_projection: mat4x4<f32>,
    model: mat4x4<f32>,
    // For the fragment shader.
    tint: vec4<f32>,
    specular_shininess: vec4<f32>,
    emissive_cutoff: vec4<f32>,
    options: vec4<f32>,
    normal_map: vec4<f32>,
    // x: first vertex of the mesh in the bound buffer
    extra: vec4<f32>,
}

@group(0) @binding(7) var<storage, read> instances: array<Instance>;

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
    let item = batch.x + instance;
    let draw = instances[item];
    let vertex = vertices[index + u32(draw.extra.x)];
    let world = draw.model * vertex.position;
    var out: VertexOutput;
    out.position = draw.view_projection * world;
    out.uv = vertex.uv.xy;
    out.world_position = world.xyz;
    out.world_normal = normal_matrix(draw.model) * vertex.normal.xyz;
    out.color = vertex_color(vertex.uv);
    out.instance = item;
    return out;
}
