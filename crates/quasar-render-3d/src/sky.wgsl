// The colors of a sky by direction. What includes this binds `sky`.
struct SkyBody {
    direction: vec4<f32>, // w: cosine of its radius
    color: vec4<f32>,     // w: glow
    look: vec4<f32>,      // radius, phase, how clearly it is seen
}
struct Sky {
    top: vec4<f32>,        // w: brightness of stars
    horizon: vec4<f32>,    // w: how far stars have turned
    haze: vec4<f32>,       // w: how much haze covers the horizon
    cloud_bright: vec4<f32>, // w: how much clouds cover
    cloud_dark: vec4<f32>,   // w: number of bodies
    light: vec4<f32>,      // toward the light; w: 1 if there is a picture, plus 2 to decode
    drifted: vec4<f32>,    // clouds x, z; turn; brightness of the picture
    sunward: vec4<f32>,    // haze toward the sun; w: sharpness, 0 is none
    ahead: vec4<f32>,      // toward the sun, flat
    air: vec4<f32>,        // dip of the horizon; how much dust sends ahead; grey; w: light left, 0 is no air
    sun: vec4<f32>,        // toward the sun
    bodies: array<SkyBody, 6>,
    // Light that air and dust scatter, 16 directions around and 32 up, as
    // `quasar_outdoors::AirView` has it. Six numbers in each.
    scattered: array<vec4<u32>, 512>,
}

// A color as it looks on a screen, as light if that is asked for. Brighter
// ones than a screen has keep how much brighter they are.
fn sky_decoded(color: vec3<f32>) -> vec3<f32> {
    if sky.light.w < 1.5 { return color; }
    let most = max(max(color.r, color.g), max(color.b, 1.0));
    let c = max(color, vec3<f32>(0.0)) / most;
    return most * mix(c / 12.92, pow((c + 0.055) / 1.055, vec3<f32>(2.4)), step(vec3<f32>(0.04045), c));
}
fn sky_has_picture() -> bool { return (u32(sky.light.w) & 1u) != 0u; }
fn sky_hash2(p: vec2<f32>) -> f32 {
    var q = fract(vec3<f32>(p.xyx) * 0.1031);
    q += dot(q, q.yzx + 33.33);
    return fract((q.x + q.y) * q.z);
}
fn sky_hash3(p: vec3<f32>) -> vec3<f32> {
    var q = fract(p * vec3<f32>(0.1031, 0.1030, 0.0973));
    q += dot(q, q.yxz + 33.33);
    return fract((q.xxy + q.yxx) * q.zyx);
}
fn sky_noise(p: vec2<f32>) -> f32 {
    let i = floor(p); let f = p - i; let w = f * f * (3.0 - 2.0 * f);
    return mix(mix(sky_hash2(i), sky_hash2(i + vec2<f32>(1.0, 0.0)), w.x),
        mix(sky_hash2(i + vec2<f32>(0.0, 1.0)), sky_hash2(i + vec2<f32>(1.0, 1.0)), w.x), w.y);
}
fn sky_billows(start: vec2<f32>, steps: i32) -> f32 {
    var p = start; var sum = 0.0; var part = 0.5;
    for (var i = 0; i < steps; i++) {
        sum += sky_noise(p) * part;
        p = vec2<f32>(p.x * 1.6 + p.y * 1.2, p.y * 1.6 - p.x * 1.2) + 17.3;
        part *= 0.5;
    }
    return sum / (1.0 - part * 2.0);
}

// Light as a color for a screen: `on_screen` in quasar-outdoors.
fn sky_encoded(light: vec3<f32>) -> vec3<f32> {
    let most = max(max(light.r, light.g), max(light.b, 1e-6));
    let shown = select(most, 1.0 - 0.5 * exp(1.0 - most * 2.0), most > 0.5);
    let c = max(light, vec3<f32>(0.0)) * (shown / most);
    return mix(c * 12.92, 1.055 * pow(c, vec3<f32>(1.0 / 2.4)) - 0.055, step(vec3<f32>(0.0031308), c));
}
struct SkyScattered { air: vec3<f32>, dust: vec3<f32> }
fn sky_scattered_at(up: i32, around: i32) -> SkyScattered {
    let v = sky.scattered[up * 16 + around];
    let a = unpack2x16float(v.x); let b = unpack2x16float(v.y); let c = unpack2x16float(v.z);
    return SkyScattered(vec3<f32>(a, b.x), vec3<f32>(b.y, c));
}
// The light that air scatters toward the eye, as `AirView::color`.
fn sky_scattered(dir: vec3<f32>) -> vec3<f32> {
    let above = asin(clamp(dir.y, -1.0, 1.0)) + sky.air.x;
    var up: f32; var i: i32;
    if above >= 0.0 {
        up = 8.0 + sqrt(min(above / (1.5707963 + sky.air.x), 1.0)) * 23.0;
        i = clamp(i32(up), 8, 30);
    } else {
        up = 7.0 - sqrt(min(-above / (1.5707963 - sky.air.x), 1.0)) * 7.0;
        i = clamp(i32(up), 0, 6);
    }
    let flat_dir = dir.xz / max(length(dir.xz), 1e-6);
    let flat_sun = sky.sun.xz / max(length(sky.sun.xz), 1e-6);
    let around = acos(clamp(dot(flat_dir, flat_sun), -1.0, 1.0)) / 3.14159265 * 15.0;
    let k = min(i32(around), 14);
    let u = around - f32(k); let v = up - f32(i);
    let a = sky_scattered_at(i, k); let b = sky_scattered_at(i, k + 1);
    let c = sky_scattered_at(i + 1, k); let d = sky_scattered_at(i + 1, k + 1);
    let air = mix(mix(a.air, b.air, u), mix(c.air, d.air, u), v);
    let dust = mix(mix(a.dust, b.dust, u), mix(c.dust, d.dust, u), v);
    let g = sky.air.y;
    let toward = dot(dir, sky.sun.xyz);
    let part = max(1.0 + g * g - 2.0 * g * toward, 1e-4);
    let ahead = 3.0 * (1.0 - g * g) * (1.0 + toward * toward) / (25.1327412 * (2.0 + g * g) * part * sqrt(part));
    return air + dust * ahead;
}

// The air alone, with the shine around the sun.
fn sky_air(dir: vec3<f32>) -> vec3<f32> {
    let up = max(dir.y, 0.0);
    var color = mix(sky.horizon.rgb, sky.top.rgb, 1.0 - exp(-up * 3.6));
    var first = 0;
    if sky.air.w > 0.0 {
        // The sun shines by itself in it.
        first = 1;
        let shown = sky_encoded(sky_scattered(dir));
        let grey = dot(shown, vec3<f32>(0.3, 0.6, 0.1)) * sky.air.w;
        color += mix(shown, grey * vec3<f32>(0.95, 1.0, 1.07), sky.air.z);
    }
    for (var i = first; i < i32(sky.cloud_dark.w); i++) {
        let b = sky.bodies[i];
        let toward = max(dot(dir, b.direction.xyz), 0.0);
        let near = pow(toward, 6.0) * 0.12 * (1.0 - up) + pow(toward, 48.0) * 0.2 + pow(toward, 600.0) * 0.45;
        color += b.color.rgb * near * b.color.w * b.look.z;
    }
    return color;
}

fn sky_clouds(dir: vec3<f32>, behind: vec3<f32>, steps: i32) -> vec3<f32> {
    let cover = sky.cloud_bright.w;
    if cover <= 0.004 || dir.y <= 0.005 { return behind; }
    let p = (dir.xz / (dir.y + 0.12)) * 1.6 + sky.drifted.xy * 0.0016;
    let shape = sky_billows(p, steps);
    let edge = 1.0 - cover * 1.05;
    let thick = smoothstep(edge * 0.85, edge * 0.85 + 0.28, shape);
    if thick <= 0.0 { return behind; }
    // Bright where there is less cloud on the way to the light.
    let toward = sky.light.xz / (abs(sky.light.y) + 0.35) * 0.22;
    let other = sky_billows(p + toward, max(steps - 2, 1));
    let shade = clamp(0.62 + (shape - other) * 2.4 - (thick - 0.5) * 0.35, 0.0, 1.0);
    var color = mix(sky.cloud_dark.rgb, sky.cloud_bright.rgb, shade);
    // A bright rim before the sun.
    let front = pow(max(dot(dir, sky.light.xyz), 0.0), 24.0);
    color += sky.cloud_bright.rgb * front * (1.0 - thick) * 0.9;
    return mix(behind, color, thick * smoothstep(0.0, 0.16, dir.y) * 0.97);
}

fn sky_covered(color: vec3<f32>, dir: vec3<f32>) -> vec3<f32> {
    // The haze that hides what is far lies along the horizon, too.
    var low = exp(-max(dir.y, 0.0) * mix(16.0, 1.2, sky.haze.w));
    // Air has haze of its own; this only hides the edge of the land.
    if sky.air.w > 0.0 { low = exp(-abs(dir.y + sin(sky.air.x)) * mix(16.0, 1.2, sky.haze.w)); }
    var haze = sky.haze.rgb;
    if sky.sunward.w > 0.0 {
        haze = mix(haze, sky.sunward.rgb, pow(max(dot(dir, sky.ahead.xyz), 0.0), sky.sunward.w));
    }
    return mix(color, haze, clamp(low * mix(0.85, 1.0, sky.haze.w), 0.0, 1.0));
}

// Without what is small: for reflections.
fn sky_soft(dir: vec3<f32>, steps: i32) -> vec3<f32> {
    var color = sky_air(dir);
    if steps > 0 { color = sky_clouds(dir, color, steps); }
    return sky_covered(color, dir);
}

fn sky_stars(dir: vec3<f32>) -> vec3<f32> {
    // They turn with the sun, around the same axis.
    let c = cos(sky.horizon.w); let s = sin(sky.horizon.w);
    let t = sky.drifted.z;
    let a = vec3<f32>(dir.x * cos(t) - dir.z * sin(t), dir.y, dir.x * sin(t) + dir.z * cos(t));
    let d = vec3<f32>(a.x * c + a.y * s, a.y * c - a.x * s, a.z);
    var sum = vec3<f32>(0.0);
    for (var i = 0; i < 2; i++) {
        let scale = select(38.0, 85.0, i == 1);
        let p = d * scale;
        let cell = floor(p);
        let h = sky_hash3(cell + f32(i) * 71.0);
        if h.x > 0.2 + sky.top.w * 0.35 { continue; }
        let at = normalize(cell + 0.3 + 0.4 * sky_hash3(cell + 19.0));
        let off = length(d - at) * scale;
        let size = 0.05 + 0.07 * h.y * h.y;
        let twinkle = mix(vec3<f32>(0.75, 0.85, 1.0), vec3<f32>(1.0, 0.86, 0.7), h.z);
        sum += twinkle * smoothstep(size, size * 0.25, off) * (0.35 + h.y);
    }
    let band = pow(max(1.0 - abs(dot(d, normalize(vec3<f32>(0.35, 0.3, 0.88)))), 0.0), 5.0);
    sum += vec3<f32>(0.05, 0.055, 0.075) * band * sky_billows(d.xy * 5.0 + d.z * 3.0, 4);
    return sum * min(sky.top.w * 1.3, 1.5);
}

fn sky_bodies(dir: vec3<f32>, behind: vec3<f32>) -> vec3<f32> {
    var color = behind;
    for (var i = 0; i < i32(sky.cloud_dark.w); i++) {
        let b = sky.bodies[i];
        let toward = dot(dir, b.direction.xyz);
        if b.look.x <= 0.0 || toward < cos(b.look.x * 1.2) { continue; }
        // Its face: across and up, from -1 to 1.
        let side = normalize(cross(vec3<f32>(0.0, 1.0, 0.0001), b.direction.xyz));
        let up = cross(b.direction.xyz, side);
        let q = vec2<f32>(dot(dir, side), dot(dir, up)) / sin(b.look.x);
        let r = length(q);
        let inside = 1.0 - smoothstep(0.96, 1.02, r);
        if inside <= 0.0 { continue; }
        var face = b.color.rgb;
        if b.color.w > 0.5 {
            face *= 3.0;
        } else {
            let ball = vec3<f32>(q, sqrt(max(1.0 - r * r, 0.0)));
            let angle = (1.0 - b.look.y) * 3.14159;
            let lit = smoothstep(-0.05, 0.25, dot(ball, vec3<f32>(sin(angle), 0.0, cos(angle))));
            face *= (0.75 + 0.35 * sky_billows(q * 2.3 + 5.0, 4)) * mix(0.02, 1.0, lit);
        }
        color = mix(color, face + sky_air(dir) * 0.5, inside * b.look.z);
    }
    return color;
}
