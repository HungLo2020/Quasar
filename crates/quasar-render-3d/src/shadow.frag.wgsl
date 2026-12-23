// Leaves holes in shadows where a mesh is see-through.
struct Instance {
    view_projection: mat4x4<f32>,
    model: mat4x4<f32>,
    // x: alpha cutoff, y: opacity
    alpha: vec4<f32>,
}

@group(0) @binding(0) var image: texture_2d<f32>;
@group(0) @binding(16) var image_sampler: sampler;
@group(0) @binding(7) var<storage, read> instances: array<Instance>;

@fragment
fn main(@location(0) uv: vec2<f32>, @location(7) @interpolate(flat) instance: u32) {
    let alpha = instances[instance].alpha;
    if textureSample(image, image_sampler, uv).a * alpha.y < alpha.x {
        discard;
    }
}
