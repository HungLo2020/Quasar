// Between linear light and sRGB.
fn linear_to_srgb(x: vec3<f32>) -> vec3<f32> {
    let low = x * 12.92;
    let high = 1.055 * pow(x, vec3<f32>(1.0 / 2.4)) - 0.055;
    return select(high, low, x <= vec3<f32>(0.0031308));
}

fn srgb_to_linear(x: vec3<f32>) -> vec3<f32> {
    let high = pow((x + 0.055) / 1.055, vec3<f32>(2.4));
    return select(high, x / 12.92, x <= vec3<f32>(0.04045));
}
