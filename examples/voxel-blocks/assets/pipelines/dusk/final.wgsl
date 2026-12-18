// Bloom, a warm grade and a vignette.
@fragment
fn fs(in: QuasarVertex) -> @location(0) vec4<f32> {
    let c = textureSample(lit, quasar_sampler, in.uv).rgb + textureSample(bloom, quasar_sampler, in.uv).rgb * 0.8;
    let graded = pow(c, vec3<f32>(1.25)) * vec3<f32>(1.08, 1.0, 0.92);
    let v = in.uv - vec2<f32>(0.5);
    let vignette = 1.0 - dot(v, v) * 1.1;
    return vec4<f32>(graded * vignette, 1.0);
}
