// Vanishes from the bottom up, with a glowing rim: change `gone` from 0 to 1.
struct Parameters {
    gone: f32,
    rim: f32,
    rim_color: vec3<f32>,
    // Holes to a unit.
    scale: f32,
}
const defaults = Parameters(0.35, 0.06, vec3<f32>(1.0, 0.5, 0.1), 7.0);
var<uniform> parameters: Parameters;

fn random(at: vec3<f32>) -> f32 {
    return fract(sin(dot(at, vec3<f32>(127.1, 311.7, 74.7))) * 43758.547);
}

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
    // `own_position` goes along when the thing moves.
    let height = in.own_position.y + 0.5;
    let left = height * 0.6 + noise(in.own_position * parameters.scale) * 0.4 - parameters.gone;
    // What is left out here casts no shadow either.
    if left < 0.0 || parameters.gone >= 1.0 { discard; }
    if parameters.gone > 0.0 && left < parameters.rim {
        out.glow = chosen_color(parameters.rim_color) * 3.0;
    }
}
