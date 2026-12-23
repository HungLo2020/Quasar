// Starts every pass of a pipeline, before its bindings and its own code.
struct QuasarInputs {
    // width, height, 1/width, 1/height
    resolution: vec4<f32>,
    // seconds, frame, 0, 0
    time: vec4<f32>,
    inverse_view_projection: mat4x4<f32>,
    camera: vec4<f32>,
    sun: vec4<f32>,
    // Camera-relative position to shadow clip space.
    shadow_view_projection: mat4x4<f32>,
    // size, 1/size, extent, 1 if the pipeline has a shadow map
    shadow: vec4<f32>,
};
struct QuasarVertex {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
};
@group(0) @binding(0) var<uniform> quasar: QuasarInputs;
@group(0) @binding(1) var quasar_sampler: sampler;
@group(0) @binding(2) var quasar_repeat_sampler: sampler;
@group(0) @binding(3) var quasar_point_sampler: sampler;
@vertex
fn quasar_fullscreen(@builtin(vertex_index) i: u32) -> QuasarVertex {
    let p = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    var out: QuasarVertex;
    out.position = vec4<f32>(p * 2.0 - 1.0, 0.0, 1.0);
    out.uv = vec2<f32>(p.x, 1.0 - p.y);
    return out;
}
// World position of a uv and a depth (0..1).
fn quasar_world(uv: vec2<f32>, depth: f32) -> vec3<f32> {
    let clip = vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, depth, 1.0);
    let w = quasar.inverse_view_projection * clip;
    return w.xyz / w.w;
}
