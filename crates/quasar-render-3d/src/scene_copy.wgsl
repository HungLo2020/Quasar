// Copies a picture for shaders to show again: its light, how far away
// everything is in the alpha, and smaller and smoother levels.
@group(0) @binding(0) var source: texture_2d<f32>;
@group(0) @binding(1) var depth: texture_depth_2d;
@group(0) @binding(2) var between: sampler;
@group(0) @binding(3) var out: texture_storage_2d<rgba16float, write>;
// Turns depth into distance along the view: .y / (depth - .x), or with .z
// everything is far away.
@group(0) @binding(4) var<uniform> lens: vec4<f32>;

@compute @workgroup_size(8, 8) fn keep(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = textureDimensions(out);
    if any(id.xy >= size) { return; }
    let color = textureLoad(source, id.xy, 0).rgb;
    let z = textureLoad(depth, id.xy, 0);
    let away = select(lens.y / (z - lens.x), 60000.0, z >= 1.0 || lens.z > 0.5);
    // Tiny bright spots would flicker, and what is no number would spread.
    let sound = select(vec3<f32>(0.0), min(color, vec3<f32>(32.0)), color >= vec3<f32>(0.0));
    textureStore(out, id.xy, vec4<f32>(sound, clamp(away, 0.0, 60000.0)));
}

@compute @workgroup_size(8, 8) fn shrink(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = textureDimensions(out);
    if any(id.xy >= size) { return; }
    let at = (vec2<f32>(id.xy) + 0.5) / vec2<f32>(size);
    // One and a half large pixels around: smooth when it is stretched.
    let off = 0.75 / vec2<f32>(size);
    var sum = textureSampleLevel(source, between, at, 0.0) * 4.0;
    for (var i = 0; i < 4; i++) {
        let side = vec2<f32>(f32(i & 1), f32(i >> 1u)) * 2.0 - 1.0;
        sum += textureSampleLevel(source, between, at + side * off, 0.0) * 2.0;
    }
    textureStore(out, id.xy, sum / 12.0);
}
