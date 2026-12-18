// Sun shadows from the pack's shadow map, lit by the normal G-buffer.
// sunlight.v[0] = shadow tint (rgb), shadow strength (a)
// sunlight.v[1] = depth bias (x), normal offset in blocks (y)
@fragment
fn fs(in: QuasarVertex) -> @location(0) vec4<f32> {
    let size = vec2<f32>(textureDimensions(depth));
    let texel = vec2<i32>(in.uv * size);
    let color = textureSample(scene, quasar_sampler, in.uv).rgb;
    let d = textureLoad(depth, texel, 0);
    let g = textureLoad(normal, texel, 0);
    // Sky, and pixels without a G-buffer normal, stay as drawn.
    if (d >= 1.0 || g.a < 0.5) {
        return vec4<f32>(color, 1.0);
    }
    let n = normalize(g.xyz);
    let to_sun = normalize(quasar.sun.xyz);
    let facing = dot(n, to_sun);
    // Positions are relative to the camera; offset along the normal
    // against acne.
    let position = quasar_world(in.uv, d) + n * sunlight.v[1].y;
    let lit = quasar_shadow(position, sunlight.v[1].x) * smoothstep(0.0, 0.25, facing);
    let shade = mix(vec3<f32>(1.0), sunlight.v[0].rgb, sunlight.v[0].a * (1.0 - lit));
    return vec4<f32>(color * shade, 1.0);
}
