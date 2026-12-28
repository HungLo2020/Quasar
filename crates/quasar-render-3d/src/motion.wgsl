// Where things that moved by themselves were in the last frame.
struct Thing {
    // Its own space to clip space, now (without the offset) and before.
    now: mat4x4<f32>,
    before: mat4x4<f32>,
    // Clip space to its own space.
    inside: mat4x4<f32>,
    // The offset of this frame, in clip space, and the size of the scene.
    frame: vec4<f32>,
    // For boxes: the corners. For meshes: their first vertices, now and before.
    low: vec4<f32>,
    high: vec4<f32>,
    vertices: vec4<u32>,
}

struct Vertex {
    position: vec4<f32>,
    normal: vec4<f32>,
    uv: vec4<f32>,
}

@group(0) @binding(0) var<uniform> thing: Thing;
@group(0) @binding(1) var depths: texture_depth_2d;
@group(1) @binding(0) var<storage, read> vertices_now: array<Vertex>;
@group(1) @binding(1) var<storage, read> vertices_before: array<Vertex>;

struct Drawn {
    @builtin(position) position: vec4<f32>,
    @location(0) now: vec4<f32>,
    @location(1) before: vec4<f32>,
}

fn drawn(now: vec4<f32>, before: vec4<f32>) -> Drawn {
    let position = vec4<f32>(now.xy + thing.frame.xy * now.w, now.zw);
    return Drawn(position, now, before);
}

fn moved(now: vec4<f32>, before: vec4<f32>) -> vec4<f32> {
    if (before.w <= 0.0) { return vec4<f32>(9.0, 9.0, 1.0, 1.0); }
    let way = (before.xy / before.w - now.xy / now.w) * vec2<f32>(0.5, -0.5);
    return vec4<f32>(way, min(before.w, 60000.0), 1.0);
}

@vertex
fn mesh(@builtin(vertex_index) index: u32) -> Drawn {
    return drawn(
        thing.now * vertices_now[index + thing.vertices.x].position,
        thing.before * vertices_before[index + thing.vertices.y].position,
    );
}

@fragment
fn mesh_moved(in: Drawn) -> @location(0) vec4<f32> {
    // Only where it is what one sees.
    let depth = textureLoad(depths, vec2<i32>(in.position.xy), 0);
    if (abs(depth - in.position.z) > 0.002 * (1.0 - depth) + 2e-7) { discard; }
    return moved(in.now, in.before);
}

@vertex
fn box(@builtin(vertex_index) index: u32) -> Drawn {
    // Two triangles for each of the six sides.
    let side = index / 6u;
    let corner = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 0.0), vec2<f32>(1.0, 0.0), vec2<f32>(1.0, 1.0),
        vec2<f32>(0.0, 0.0), vec2<f32>(1.0, 1.0), vec2<f32>(0.0, 1.0),
    )[index % 6u];
    let flat_side = vec3<f32>(f32(side % 2u), corner);
    var at = flat_side;
    if (side / 2u == 1u) { at = flat_side.zxy; }
    if (side / 2u == 2u) { at = flat_side.yzx; }
    let point = vec4<f32>(mix(thing.low.xyz, thing.high.xyz, at), 1.0);
    return drawn(thing.now * point, thing.before * point);
}

@fragment
fn box_moved(in: Drawn) -> @location(0) vec4<f32> {
    // What one sees there belongs to it if it is in the box.
    let depth = textureLoad(depths, vec2<i32>(in.position.xy), 0);
    let uv = in.position.xy / thing.frame.zw;
    let clip = uv * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0) - thing.frame.xy;
    let found = thing.inside * vec4<f32>(clip, depth, 1.0);
    let point = found.xyz / found.w;
    let room = 0.001 * length(thing.high.xyz - thing.low.xyz);
    if (depth >= 1.0 || any(point < thing.low.xyz - room) || any(point > thing.high.xyz + room)) {
        discard;
    }
    let own = vec4<f32>(point, 1.0);
    return moved(thing.now * own, thing.before * own);
}
