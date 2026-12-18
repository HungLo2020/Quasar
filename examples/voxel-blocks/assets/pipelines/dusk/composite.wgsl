// Dusk sky where nothing was drawn, and warm distance haze over terrain.
// look.v[0] = haze colour (rgb), haze density (a)
// look.v[1] = sun glow colour (rgb), glow strength (a)
@fragment
fn fs(in: QuasarVertex) -> @location(0) vec4<f32> {
    let size = vec2<f32>(textureDimensions(depth));
    let d = textureLoad(depth, vec2<i32>(in.uv * size), 0);
    let color = textureSample(scene, quasar_sampler, in.uv).rgb;
    // Positions are relative to the camera.
    let ray = normalize(quasar_world(in.uv, 1.0));
    let sun = normalize(quasar.sun.xyz);
    let glow = pow(max(dot(ray, sun), 0.0), 8.0) * look.v[1].a;
    let height = clamp(ray.y * 2.5, 0.0, 1.0);
    let sky = mix(vec3<f32>(0.95, 0.55, 0.35), vec3<f32>(0.18, 0.2, 0.45), height) + look.v[1].rgb * glow;
    if (d >= 1.0) {
        return vec4<f32>(sky, 1.0);
    }
    let distance = length(quasar_world(in.uv, d));
    let haze = 1.0 - exp(-distance * look.v[0].a);
    let tint = mix(look.v[0].rgb, sky, 0.5);
    return vec4<f32>(mix(color * vec3<f32>(1.05, 0.92, 0.85), tint, haze), 1.0);
}
