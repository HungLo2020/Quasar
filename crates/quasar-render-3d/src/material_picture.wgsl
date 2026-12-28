// Draws with the shader of a material. After it, `vertices.wgsl` and the
// built-in surface.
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
    let draw = instanceData.items[item];
    let vertex = vertices[index + u32(draw.extra.x)];
    var moved = Shape(vertex.position.xyz, vertex.normal.xyz, vertex.uv.xy);
    let color = vertex_color(vertex.uv);
    shape(ShapeInput(draw.model, color, bitcast<f32>(batch.y)), &moved);
    let world = draw.model * vec4<f32>(moved.position, 1.0);
    var out: ShapedVertex;
    out.position = draw.viewProjection * world;
    out.uv = moved.uv;
    out.world_position = world.xyz;
    out.world_normal = normal_matrix(draw.model) * moved.normal;
    out.color = color;
    out.own_position = moved.position;
    out.instance = item;
    return out;
}
@fragment
fn shaded_surface(in: ShapedVertex, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    let draw = instanceData.items[in.instance];
    let normal = plain_normal(in.world_normal, draw, front);
    var s = material_surface(draw, in.uv, in.world_position, normal, in.color);
    let toward = safe_normal(lighting.eye.xyz - in.world_position);
    surface(SurfaceInput(in.uv, in.position.xy, in.world_position, in.own_position, normal, toward, in.color, front, bitcast<f32>(batch.y)), &s);
    s.normal = safe_normal(s.normal);
    s.opacity = clamp(s.opacity, 0.0, 1.0);
    s.metal = clamp(s.metal, 0.0, 1.0);
    s.roughness = clamp(s.roughness, 0.0, 1.0);
    s.transmission = clamp(s.transmission, 0.0, 1.0);
    return shown_surface(draw, s, in.world_position, normal);
}
