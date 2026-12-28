// Fits a picture to another size. After `fullscreen.wgsl`.
struct Sizes {
    // xy: of the picture, zw: of the output
    sizes: vec4<f32>,
    // x: how much edges are sharpened, from 0 to 1,
    // y: 1 for a picture of light, 0 for one of colors
    more: vec4<f32>,
}

@group(0) @binding(0) var picture: texture_2d<f32>;
@group(0) @binding(1) var<uniform> numbers: Sizes;

// In a picture of light, very bright pixels must not outweigh all others.
fn soften(color: vec3<f32>) -> vec3<f32> {
    let c = clamp(color, vec3<f32>(0.0), vec3<f32>(65000.0));
    return c / (1.0 + numbers.more.y * max(c.r, max(c.g, c.b)));
}

fn harden(color: vec3<f32>) -> vec3<f32> {
    return color / max(1.0 - numbers.more.y * max(color.r, max(color.g, color.b)), 1.0 / 65000.0);
}

fn read(at: vec2<i32>) -> vec3<f32> {
    let last = vec2<i32>(numbers.sizes.xy) - 1;
    return soften(textureLoad(picture, clamp(at, vec2<i32>(0), last), 0).rgb);
}

// Catmull-Rom (b = 0, c = 0.5); a larger `c` sharpens.
fn cubic(x: f32, c: f32) -> f32 {
    let a = abs(x);
    if (a < 1.0) { return ((2.0 - c) * a - (3.0 - c)) * a * a + 1.0; }
    if (a < 2.0) { return ((-c * a + 5.0 * c) * a - 8.0 * c) * a + 4.0 * c; }
    return 0.0;
}

@fragment
fn enlarge(in: Fullscreen) -> @location(0) vec4<f32> {
    let at = in.uv * numbers.sizes.xy - 0.5;
    let first = vec2<i32>(floor(at));
    let f = at - floor(at);
    let c = 0.5 + 0.4 * numbers.more.x;
    var sum = vec4<f32>(0.0);
    var low = vec3<f32>(1.0);
    var high = vec3<f32>(0.0);
    for (var y = -1; y <= 2; y++) {
        for (var x = -1; x <= 2; x++) {
            let color = read(first + vec2<i32>(x, y));
            let weight = cubic(f32(x) - f.x, c) * cubic(f32(y) - f.y, c);
            sum += vec4<f32>(color, 1.0) * weight;
            if (x >= 0 && x <= 1 && y >= 0 && y <= 1) {
                low = min(low, color);
                high = max(high, color);
            }
        }
    }
    // No bright or dark seams along edges.
    return vec4<f32>(harden(clamp(sum.rgb / sum.w, low, high)), 1.0);
}

@fragment
fn shrink(in: Fullscreen) -> @location(0) vec4<f32> {
    // The mean of the pixels that fall into this one, by how much of each does.
    let scale = numbers.sizes.xy / numbers.sizes.zw;
    let start = in.uv * numbers.sizes.xy - scale * 0.5;
    let end = start + scale;
    var sum = vec4<f32>(0.0);
    for (var y = i32(floor(start.y)); y < i32(ceil(end.y)); y++) {
        for (var x = i32(floor(start.x)); x < i32(ceil(end.x)); x++) {
            let corner = vec2<f32>(f32(x), f32(y));
            let part = min(end, corner + 1.0) - max(start, corner);
            let weight = max(part.x, 0.0) * max(part.y, 0.0);
            sum += vec4<f32>(read(vec2<i32>(x, y)), 1.0) * weight;
        }
    }
    return vec4<f32>(harden(sum.rgb / max(sum.w, 1e-6)), 1.0);
}
