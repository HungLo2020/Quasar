// The same as `patchy` in quasar-terrain.
fn wave(x: f32, z: f32) -> f32 { return (sin(x) + sin(z)) * 0.25 + 0.5; }
fn patchy(amount: f32, x: f32, z: f32) -> f32 {
    if amount >= 1.0 { return 1.0; }
    let noise = wave(x * 0.071 + z * 0.043, z * 0.083 - x * 0.037) * 0.6
        + wave(x * 0.31 - z * 0.17, z * 0.29 + x * 0.21) * 0.4;
    return clamp((amount * 1.4 - noise) / 0.4, 0.0, 1.0);
}
