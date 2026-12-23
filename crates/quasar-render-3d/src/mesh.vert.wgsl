// Unlit meshes, shaded a little by one direction. After `vertices.wgsl`.
struct Instance {
    view_projection: mat4x4<f32>,
    model: mat4x4<f32>,
    tint: vec4<f32>,
    // xyz: toward the light, w: first vertex of the mesh in the bound buffer
    light: vec4<f32>,
}

@group(0) @binding(7) var<storage, read> instances: array<Instance>;

struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
}

@vertex
fn main(@builtin(instance_index) instance: u32, @builtin(vertex_index) index: u32) -> VertexOutput {
    let draw = instances[batch.x + instance];
    let vertex = vertices[index + u32(draw.light.w)];
    var normal = normal_matrix(draw.model) * vertex.normal.xyz;
    // A vertex without a normal must not become NaN.
    normal /= max(length(normal), 1e-20);
    let lit = 0.3 + 0.7 * max(dot(normal, normalize(draw.light.xyz)), 0.0);
    var out: VertexOutput;
    out.position = draw.view_projection * draw.model * vertex.position;
    out.uv = vertex.uv.xy;
    out.color = vec4<f32>(draw.tint.rgb * lit, draw.tint.a) * vertex_color(vertex.uv);
    return out;
}
