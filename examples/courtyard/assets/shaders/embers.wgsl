// Embers: dark crusts drift on something that glows.
struct Parameters {
    glow_color: vec3<f32>,
    brightness: f32,
    // Crusts to a unit.
    scale: f32,
    speed: f32,
    // How much of it is crust, from 0 to 1.
    crust: f32,
}
const defaults = Parameters(vec3<f32>(1.0, 0.32, 0.04), 3.0, 2.0, 0.15, 0.55);
var<uniform> parameters: Parameters;

fn random(at: vec3<f32>) -> f32 {
    return fract(sin(dot(at, vec3<f32>(127.1, 311.7, 74.7))) * 43758.547);
}

// Clouds without a picture, from 0 to 1.
fn noise(at: vec3<f32>) -> f32 {
    let cell = floor(at);
    let part = fract(at);
    let s = part * part * (3.0 - 2.0 * part);
    let step = vec2<f32>(0.0, 1.0);
    let low = mix(mix(random(cell), random(cell + step.yxx), s.x),
        mix(random(cell + step.xyx), random(cell + step.yyx), s.x), s.y);
    let high = mix(mix(random(cell + step.xxy), random(cell + step.yxy), s.x),
        mix(random(cell + step.xyy), random(cell + step.yyy), s.x), s.y);
    return mix(low, high, s.z);
}

fn surface(in: SurfaceInput, out: ptr<function, Surface>) {
    let drift = vec3<f32>(0.6, 1.0, 0.3) * in.time * parameters.speed;
    let at = in.position * parameters.scale;
    let large = noise(at + drift);
    let small = noise(at * 2.7 - drift * 1.6 + large * 2.0);
    let height = large * 0.65 + small * 0.35;
    let hot = smoothstep(parameters.crust + 0.12, parameters.crust - 0.12, 1.0 - height);
    out.color = mix(vec3<f32>(0.03, 0.025, 0.025), vec3<f32>(0.1, 0.02, 0.0), hot);
    out.roughness = mix(0.95, 0.5, hot);
    out.glow = chosen_color(parameters.glow_color) * parameters.brightness * hot * hot;
}
