// A light warm grade over the lit image.
@fragment
fn fs(in: QuasarVertex) -> @location(0) vec4<f32> {
    let c = textureSample(lit, quasar_sampler, in.uv).rgb;
    let graded = c * vec3<f32>(1.04, 1.0, 0.95);
    return vec4<f32>(clamp(graded, vec3<f32>(0.0), vec3<f32>(1.0)), 1.0);
}
