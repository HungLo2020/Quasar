// Bright areas for bloom, at half resolution.
@fragment
fn fs(in: QuasarVertex) -> @location(0) vec4<f32> {
    let c = textureSample(lit, quasar_sampler, in.uv).rgb;
    let l = dot(c, vec3<f32>(0.2126, 0.7152, 0.0722));
    return vec4<f32>(c * smoothstep(0.55, 0.9, l), 1.0);
}
