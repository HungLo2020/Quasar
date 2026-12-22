// Draws a map of how bright each pixel of a 2D scene is, and multiplies the
// scene with it.

struct View {
    to_clip: mat4x4<f32>,
    // The size of a square of light in the world, or 0; and how many steps of
    // brightness there are, or 0.
    pixel: f32,
    levels: f32,
    // The most that lights can add up to.
    brightest: f32,
    unused: f32,
}

@group(0) @binding(0) var<uniform> view: View;
@group(1) @binding(0) var image: texture_2d<f32>;
@group(1) @binding(1) var image_sampler: sampler;

struct Corner {
    @location(0) at: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) a: vec4<f32>,
    @location(3) b: vec4<f32>,
}

struct Point {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) @interpolate(flat) a: vec4<f32>,
    @location(2) @interpolate(flat) b: vec4<f32>,
}

@vertex
fn corner(in: Corner) -> Point {
    return Point(view.to_clip * vec4(in.at, 1.0), in.uv, in.a, in.b);
}

fn squares(at: vec2<f32>, size: f32) -> vec2<f32> {
    if size <= 0.0 {
        return at;
    }
    return (floor(at / size) + 0.5) * size;
}

// The light in the tiles of a map. `uv` is in tiles; `a` is the first tile of
// the image and the size of a square of light in tiles.
@fragment
fn field(in: Point) -> @location(0) vec4<f32> {
    let at = squares(in.uv, in.a.z) - in.a.xy;
    let size = vec2<f32>(textureDimensions(image));
    return vec4(textureSampleLevel(image, image_sampler, at / size, 0.0).rgb, 1.0);
}

const TURN = 6.2831853;

// Whether light gets as far as `part` of the range toward a place in the
// turn around it.
fn reaches(row: i32, turn: f32, part: f32) -> f32 {
    let count = i32(textureDimensions(image).x);
    let at = fract(turn) * f32(count) - 0.5;
    let first = i32(floor(at));
    let a = textureLoad(image, vec2((first + count) % count, row), 0).r;
    let b = textureLoad(image, vec2((first + 1) % count, row), 0).r;
    return mix(step(part, a), step(part, b), fract(at));
}

struct Lamp {
    @builtin(position) clip: vec4<f32>,
    @location(0) way: vec2<f32>,
    @location(1) @interpolate(flat) color: vec4<f32>,
    @location(2) @interpolate(flat) beam: vec4<f32>,
    @location(3) @interpolate(flat) middle: vec2<f32>,
}

@vertex
fn lamp_corner(in: Corner) -> Lamp {
    return Lamp(view.to_clip * vec4(in.at, 1.0), in.uv, in.a, in.b, in.at.xy - in.uv);
}

// One light. `way` leads from it into the world; `color` is its color and
// range; `beam` its row of shadows (or -1), their softness, the cosine of half
// its beam and where the beam points.
@fragment
fn lamp(in: Lamp) -> @location(0) vec4<f32> {
    let way = squares(in.way + in.middle, view.pixel) - in.middle;
    let part = length(way) / in.color.a;
    let left = clamp(1.0 - part * part, 0.0, 1.0);
    var bright = left * left;
    let beam = in.beam.z;
    if beam > -1.0 {
        let toward = vec2(cos(in.beam.w), sin(in.beam.w));
        let facing = dot(way, toward) / max(length(way), 1e-6);
        bright *= smoothstep(beam, mix(beam, 1.0, 0.2), facing);
    }
    let row = i32(in.beam.x);
    if row >= 0 && bright > 0.0 {
        let turn = atan2(way.y, way.x) / TURN;
        var lit = 0.0;
        for (var i = -3; i <= 3; i++) {
            lit += reaches(row, turn + f32(i) * in.beam.y * 0.012, part);
        }
        bright *= lit / 7.0;
    }
    return vec4(in.color.rgb * bright, 1.0);
}

// The shape of something that glows; `a.x` is how much.
struct Glow {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) bright: f32,
}

@vertex
fn glow_corner(in: Corner) -> Glow {
    return Glow(view.to_clip * vec4(in.at, 1.0), in.uv, in.a.x);
}

@fragment
fn glow(in: Glow) -> @location(0) vec4<f32> {
    return vec4(vec3(textureSample(image, image_sampler, in.uv).a * in.bright), 1.0);
}

@vertex
fn everywhere(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    return vec4(f32(i & 1u) * 4.0 - 1.0, f32(i >> 1u) * 4.0 - 1.0, 0.0, 1.0);
}

@fragment
fn apply(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    var light = textureLoad(image, vec2<i32>(at.xy), 0).rgb;
    let most = max(max(light.r, light.g), max(light.b, 1e-5));
    var now = most;
    // A lamp in the sun: above 1, more light makes less and less difference.
    let above = view.brightest - 1.0;
    if above <= 0.0 {
        now = min(now, view.brightest);
    } else if now > 1.0 {
        now = 1.0 + above * (1.0 - exp((1.0 - now) / above));
    }
    if view.levels > 0.0 {
        now = round(now * view.levels) / view.levels;
    }
    light *= now / most;
    return vec4(light, 1.0);
}
