// Shadows of things whose material has a shader. After it and
// `vertices.wgsl`.
struct ShadowInstance {
    view_projection: mat4x4<f32>,
    model: mat4x4<f32>,
    // x: alpha cutoff, y: opacity, z: first vertex of the mesh in the bound
    // buffer, w: the time
    alpha: vec4<f32>,
}
@group(0) @binding(0) var image: texture_2d<f32>;
@group(0) @binding(16) var image_sampler: sampler;
@group(0) @binding(7) var<storage, read> instances: array<ShadowInstance>;
// Colors don't matter in shadows.
fn chosen_color(c: vec3<f32>) -> vec3<f32> { return c; }
struct ShapedVertex {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) world_position: vec3<f32>,
    @location(2) world_normal: vec3<f32>,
    @location(3) color: vec4<f32>,
    @location(4) own_position: vec3<f32>,
    @location(7) @interpolate(flat) instance: u32,
}
@vertex
fn shaped_vertex(@builtin(instance_index) instance: u32, @builtin(vertex_index) index: u32) -> ShapedVertex {
    let item = batch.x + instance;
    let draw = instances[item];
    let vertex = vertices[index + u32(draw.alpha.z)];
    var moved = Shape(vertex.position.xyz, vertex.normal.xyz, vertex.uv.xy);
    let color = vertex_color(vertex.uv);
    shape(ShapeInput(draw.model, color, draw.alpha.w), &moved);
    let world = draw.model * vec4<f32>(moved.position, 1.0);
    var out: ShapedVertex;
    out.position = draw.view_projection * world;
    out.uv = moved.uv;
    out.world_position = world.xyz;
    out.world_normal = normal_matrix(draw.model) * moved.normal;
    out.color = color;
    out.own_position = moved.position;
    out.instance = item;
    return out;
}
@fragment
fn shaded_surface(in: ShapedVertex, @builtin(front_facing) front: bool) {
    let alpha = instances[in.instance].alpha;
    let texel = textureSample(image, image_sampler, in.uv);
    let normal = in.world_normal / max(length(in.world_normal), 1e-20);
    var s = Surface(texel.rgb, texel.a * alpha.y, normal, 0.0, vec3<f32>(0.0), 1.0, 0.04, 1.0, 0.0, 0.0);
    surface(SurfaceInput(in.uv, in.position.xy, in.world_position, in.own_position, normal, normal, in.color, front, alpha.w), &s);
    if s.opacity < alpha.x {
        discard;
    }
}
