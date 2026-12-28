// The meshes of a `MeshScene` into a shadow map. After `vertices.wgsl` and
// `Instance` of `surface.vert.wgsl`.
@group(0) @binding(0) var image: texture_2d<f32>;
@group(0) @binding(16) var image_sampler: sampler;
@group(0) @binding(7) var<storage, read> instances: array<Instance>;
@group(1) @binding(0) var<storage, read> shown: array<u32>;
@group(1) @binding(1) var<uniform> view_projection: mat4x4<f32>;
@group(1) @binding(2) var<uniform> first: vec4<u32>;

struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    // x: opacity, y: alpha cutoff
    @location(1) @interpolate(flat) alpha: vec2<f32>,
}

@vertex
fn main(@builtin(instance_index) instance: u32, @builtin(vertex_index) index: u32) -> VertexOutput {
    let item = shown[first.x + instance];
    let vertex = vertices[index + u32(instances[item].extra.x)];
    var out: VertexOutput;
    out.position = view_projection * instances[item].model * vertex.position;
    out.uv = vertex.uv.xy;
    out.alpha = vec2<f32>(instances[item].tint.a, instances[item].emissive_cutoff.a);
    return out;
}

@fragment
fn holes(@location(0) uv: vec2<f32>, @location(1) @interpolate(flat) alpha: vec2<f32>) {
    if textureSample(image, image_sampler, uv).a * alpha.x < alpha.y {
        discard;
    }
}
