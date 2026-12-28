// Cloth that hangs from its upper edge and sways, with a pattern on it. The
// two banners differ only in their settings.
struct Parameters {
    color: vec3<f32>,
    pattern_color: vec3<f32>,
    // How far the lower edge swings, in units.
    sway: f32,
    speed: f32,
}
const defaults = Parameters(vec3<f32>(0.55, 0.08, 0.07), vec3<f32>(0.9, 0.68, 0.25), 0.16, 1.7);
var<uniform> parameters: Parameters;

const reach = 0.5;

// The way forward at a place, `x` across and `down` from the upper edge.
fn wave(x: f32, down: f32, time: f32) -> f32 {
    let t = time * parameters.speed;
    // Away from the wall, never into it.
    let slow = 0.5 + 0.5 * sin(t - down * 2.2 + x * 1.1);
    let ripple = 0.12 + 0.12 * sin(t * 2.3 - down * 6.0 + x * 4.0);
    return clamp((slow + ripple) * parameters.sway * down, 0.0, reach);
}

fn shape(in: ShapeInput, out: ptr<function, Shape>) {
    let x = out.position.x;
    let down = -out.position.y;
    // Each banner has its own time.
    let time = in.time + in.place[3].z * 1.7 + in.place[3].x;
    let here = wave(x, down, time);
    let across = wave(x + 0.02, down, time) - here;
    let along = wave(x, down + 0.02, time) - here;
    out.position.z += here;
    out.normal = normalize(vec3<f32>(-across, along, 0.02));
}

fn surface(in: SurfaceInput, out: ptr<function, Surface>) {
    let at = in.uv;
    // From the edge, in units: the cloth is 1 wide and 2 long.
    let edge = min(min(at.x, 1.0 - at.x), at.y * 2.0);
    // The lower end is cut to two points.
    let end = 2.0 - at.y * 2.0 - 0.28 * (1.0 - abs(at.x * 2.0 - 1.0));
    if end < 0.0 { discard; }
    let border = min(edge, end);
    let seam = smoothstep(0.05, 0.06, border) - smoothstep(0.09, 0.1, border);
    let middle = abs(at - vec2<f32>(0.5, 0.42)) * vec2<f32>(1.0, 2.0);
    let diamond = middle.x * 1.5 + middle.y;
    let sign = smoothstep(0.42, 0.41, diamond) - smoothstep(0.3, 0.29, diamond)
        + smoothstep(0.16, 0.15, diamond);
    let thread = 0.92 + 0.08 * sin(at.x * 420.0) * sin(at.y * 840.0);
    let color = mix(parameters.color, parameters.pattern_color, clamp(seam + sign, 0.0, 1.0));
    out.color = chosen_color(color) * thread;
    out.roughness = 0.9;
}
