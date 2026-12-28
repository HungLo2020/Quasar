// What a material looks like in each place. Its settings are in the material;
// what is here is what they usually are.
struct Parameters {
    color: vec3<f32>,
    speed: f32,
}
const defaults = Parameters(vec3<f32>(1.0, 0.6, 0.2), 1.0);
var<uniform> parameters: Parameters;

// `out` has what the material says: change what you want to. `in` has the place
// (`in.position`, `in.uv`), the way to the eye and the time.
fn surface(in: SurfaceInput, out: ptr<function, Surface>) {
    let bright = 0.5 + 0.5 * sin(in.time * parameters.speed + in.position.y * 6.0);
    out.color = chosen_color(parameters.color) * bright;
}
