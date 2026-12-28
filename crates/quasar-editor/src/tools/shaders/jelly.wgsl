// Wobbles. `shape` moves the corners of the mesh, also in its shadow.
struct Parameters {
    // How far, in units of the mesh.
    strength: f32,
    // Waves to a unit.
    waves: f32,
    speed: f32,
}
const defaults = Parameters(0.06, 9.0, 4.0);
var<uniform> parameters: Parameters;

// No corner moves further than this.
const reach = 0.25;

fn shape(in: ShapeInput, out: ptr<function, Shape>) {
    let wave = sin(out.position.y * parameters.waves + in.time * parameters.speed)
        * cos(out.position.x * parameters.waves * 0.8 - in.time * parameters.speed * 0.7);
    out.position += out.normal * clamp(wave * parameters.strength, -reach, reach);
}
