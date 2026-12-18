// A 5x5 tent blur of the bright pass.
@fragment
fn fs(in: QuasarVertex) -> @location(0) vec4<f32> {
    let texel = 1.0 / vec2<f32>(textureDimensions(bright));
    var sum = vec3<f32>(0.0);
    var weight = 0.0;
    for (var y = -2; y <= 2; y = y + 1) {
        for (var x = -2; x <= 2; x = x + 1) {
            let w = f32(3 - abs(x)) * f32(3 - abs(y));
            sum = sum + textureSample(bright, quasar_sampler, in.uv + vec2<f32>(f32(x), f32(y)) * texel * 1.5).rgb * w;
            weight = weight + w;
        }
    }
    return vec4<f32>(sum / weight, 1.0);
}
