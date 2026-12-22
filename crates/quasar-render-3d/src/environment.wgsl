// Makes pictures of surroundings, after `octahedron.wgsl` and `sky.wgsl`.
struct Make {
    // Size of the square, roughness, whether there is a sky, whether light
    // from all around is scaled to be `below` together.
    info: vec4<f32>,
    // Without a sky: from above, and from below. w of the first: how bright
    // the ground is, next to the horizon.
    above: vec4<f32>,
    below: vec4<f32>,
}
@group(0) @binding(0) var<uniform> sky: Sky;
@group(0) @binding(1) var<uniform> make: Make;
@group(0) @binding(2) var picture: texture_2d<f32>;
@group(0) @binding(3) var around: sampler;
@group(0) @binding(4) var source: texture_2d<f32>;
@group(0) @binding(5) var cube: texture_cube<f32>;
@group(0) @binding(6) var out: texture_storage_2d<rgba16float, write>;
@group(0) @binding(7) var between: sampler;

const PI: f32 = 3.14159265;
fn way(id: vec3<u32>) -> vec3<f32> {
    return normalize(octa_way(octa_pixel(vec2<f32>(id.xy) + 0.5, make.info.x)));
}
fn from_source(dir: vec3<f32>, level: f32) -> vec3<f32> {
    // Levels below 8 pixels have no room for their edges.
    let size = f32(textureDimensions(source).x);
    let low = floor(level);
    let a = size / exp2(low); let b = a * 0.5;
    let first = textureSampleLevel(source, between, octa_at(dir, a) / a, low).rgb;
    if level - low < 0.001 { return first; }
    return mix(first, textureSampleLevel(source, between, octa_at(dir, b) / b, low + 1.0).rgb, level - low);
}

// What is all around, without the sun itself: that is a light.
@compute @workgroup_size(8, 8) fn sky_picture(@builtin(global_invocation_id) id: vec3<u32>) {
    if f32(id.x) >= make.info.x || f32(id.y) >= make.info.x { return; }
    let dir = way(id);
    var color: vec3<f32>;
    if make.info.z < 0.5 {
        // A soft room: brighter from above.
        color = mix(make.below.rgb, make.above.rgb, smoothstep(-0.7, 0.7, dir.y));
    } else {
        let up = normalize(vec3<f32>(dir.x, max(dir.y, 0.0), dir.z + 1e-5));
        if sky_has_picture() {
            let across = atan2(dir.z, dir.x) / (2.0 * PI) + 0.5 + sky.drifted.z / (2.0 * PI);
            let down = acos(clamp(dir.y, -1.0, 1.0)) / PI;
            color = min(sky_decoded(textureSampleLevel(picture, around, vec2<f32>(across, down), 0.0).rgb) * sky.drifted.w, vec3<f32>(64.0));
            color = mix(color, sky_decoded(sky.haze.rgb), sky.haze.w);
        } else {
            color = sky_decoded(sky_soft(up, 4));
            // The ground is darker than the horizon.
            color *= mix(make.above.w, 1.0, smoothstep(-0.12, 0.0, dir.y));
        }
    }
    textureStore(out, id.xy, vec4<f32>(color, 1.0));
}

// From six pictures along the axes.
@compute @workgroup_size(8, 8) fn room_picture(@builtin(global_invocation_id) id: vec3<u32>) {
    if f32(id.x) >= make.info.x || f32(id.y) >= make.info.x { return; }
    let dir = way(id);
    let color = textureSampleLevel(cube, between, vec3<f32>(dir.xy, -dir.z), 0.0).rgb;
    textureStore(out, id.xy, vec4<f32>(min(max(color, vec3<f32>(0.0)), vec3<f32>(256.0)), 1.0));
}

// Half as large as `source`.
@compute @workgroup_size(8, 8) fn smaller(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = make.info.x;
    if f32(id.x) >= size || f32(id.y) >= size { return; }
    let big = f32(textureDimensions(source).x);
    var sum = vec3<f32>(0.0);
    for (var i = 0; i < 4; i++) {
        let off = vec2<f32>(f32(i & 1), f32(i >> 1u)) * 0.5 + 0.25;
        let dir = octa_way(octa_pixel(vec2<f32>(id.xy) + off, size));
        sum += textureSampleLevel(source, between, octa_at(dir, big) / big, 0.0).rgb;
    }
    textureStore(out, id.xy, vec4<f32>(sum * 0.25, 1.0));
}

fn spread(i: u32, count: u32) -> vec2<f32> {
    return vec2<f32>((f32(i) + 0.5) / f32(count), f32(reverseBits(i)) * 2.3283064365386963e-10);
}

// As a surface of one roughness mirrors it.
@compute @workgroup_size(8, 8) fn rougher(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = make.info.x;
    if f32(id.x) >= size || f32(id.y) >= size { return; }
    let n = way(id);
    let a = make.info.y * make.info.y; let a2 = a * a;
    let side = normalize(cross(select(vec3<f32>(0.0, 1.0, 0.0), vec3<f32>(1.0, 0.0, 0.0), abs(n.y) > 0.9), n));
    let up = cross(n, side);
    let full = f32(textureDimensions(source).x);
    let count = 96u;
    var sum = vec3<f32>(0.0); var total = 0.0;
    for (var i = 0u; i < count; i++) {
        let r = spread(i, count);
        let c = sqrt((1.0 - r.y) / (1.0 + (a2 - 1.0) * r.y));
        let s = sqrt(max(1.0 - c * c, 0.0));
        let h = side * (cos(r.x * 2.0 * PI) * s) + up * (sin(r.x * 2.0 * PI) * s) + n * c;
        let l = 2.0 * c * h - n;
        let nl = dot(n, l);
        if nl <= 0.0 { continue; }
        // One look stands for as much of the picture as others leave to it.
        let d = c * c * (a2 - 1.0) + 1.0;
        let chance = a2 / (PI * d * d) * 0.25;
        let part = 1.0 / (f32(count) * chance);
        let pixel = 4.0 * PI / (full * full);
        let level = clamp(0.5 * log2(part / pixel) + 1.0, 0.0, 5.0);
        sum += from_source(l, level) * nl; total += nl;
    }
    textureStore(out, id.xy, vec4<f32>(sum / max(total, 1e-4), 1.0));
}

// What a matte surface facing each way gets.
@compute @workgroup_size(8, 8) fn soft(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = make.info.x;
    if f32(id.x) >= size || f32(id.y) >= size { return; }
    let n = way(id);
    let samples = 32.0;
    let level = i32(log2(f32(textureDimensions(source).x) / samples) + 0.5);
    var sum = vec3<f32>(0.0); var total = 0.0;
    var all = vec3<f32>(0.0); var every = 0.0;
    for (var y = 1; y < 31; y++) {
        for (var x = 1; x < 31; x++) {
            let v = octa_way(octa_pixel(vec2<f32>(f32(x), f32(y)) + 0.5, samples));
            let long = length(v);
            let share = 1.0 / (long * long * long);
            let color = textureLoad(source, vec2<i32>(x, y), level).rgb;
            all += color * share; every += share;
            let toward = max(dot(v / long, n), 0.0) * share;
            sum += color * toward; total += toward;
        }
    }
    var scale = vec3<f32>(1.0);
    if make.info.w > 0.0 {
        scale = make.below.rgb / max(all / every, vec3<f32>(1e-5));
    }
    textureStore(out, id.xy, vec4<f32>(sum / max(total, 1e-5) * scale, 1.0));
}
