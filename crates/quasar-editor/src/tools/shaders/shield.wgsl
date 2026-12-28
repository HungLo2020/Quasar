// A see-through shell that is brighter at its edge, with bands that move up.
const see_through = true;

struct Parameters {
    color: vec3<f32>,
    brightness: f32,
    // How narrow its bright edge is.
    edge: f32,
    // Bands to a unit.
    bands: f32,
    speed: f32,
}
const defaults = Parameters(vec3<f32>(0.2, 0.7, 1.0), 1.5, 2.5, 5.0, 0.6);
var<uniform> parameters: Parameters;

fn surface(in: SurfaceInput, out: ptr<function, Surface>) {
    let facing = abs(dot(in.normal, in.toward_eye));
    let edge = pow(1.0 - facing, parameters.edge);
    let band = fract(in.position.y * parameters.bands - in.time * parameters.speed);
    let line = smoothstep(0.8, 1.0, band) * 0.35;
    out.color = vec3<f32>(0.0);
    out.glow = chosen_color(parameters.color) * parameters.brightness * (edge + line);
    out.opacity = clamp(edge + line * 0.6 + 0.06, 0.0, 0.9);
}
