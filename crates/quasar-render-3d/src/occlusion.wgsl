// How much of the light from all around reaches what is seen, from depth
// alone (Jimenez et al., "Practical Realtime Strategies for Accurate Indirect
// Occlusion"). `openness` finds it at half the size, `fade` smooths it into
// the alpha of the scene, and `darken` applies that.
struct Params {
    // Between clip space and the world as seen from the eye.
    from_clip: mat4x4<f32>,
    to_clip: mat4x4<f32>,
    // Pixels across the scene, and across the half-size picture.
    size: vec4<f32>,
    // Where the camera's right, up and forward are; w: how far to look, how
    // strong the shade is, and whether nothing gets smaller with distance.
    right: vec4<f32>,
    up: vec4<f32>,
    forward: vec4<f32>,
    // Directions, and steps to each side.
    steps: vec4<f32>,
};
@group(0) @binding(0) var scene_depth: texture_depth_2d;
@group(0) @binding(1) var<uniform> params: Params;
@group(0) @binding(2) var opened: texture_2d<f32>;

const PI: f32 = 3.14159265;

@vertex
fn fullscreen(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let uv = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    return vec4<f32>(uv * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0), 0.0, 1.0);
}

fn depth_at(pixel: vec2<i32>) -> f32 {
    return textureLoad(scene_depth, clamp(pixel, vec2<i32>(0), vec2<i32>(params.size.xy) - 1), 0);
}
// Where a pixel is, as seen from the eye.
fn place(pixel: vec2<i32>, depth: f32) -> vec3<f32> {
    let uv = (vec2<f32>(pixel) + 0.5) / params.size.xy;
    let at = params.from_clip * vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, depth, 1.0);
    return at.xyz / at.w;
}
fn place_of(pixel: vec2<i32>) -> vec3<f32> {
    let inside = clamp(pixel, vec2<i32>(0), vec2<i32>(params.size.xy) - 1);
    return place(inside, depth_at(inside));
}
// The surface at a pixel, along the neighbors that are on it.
fn normal_at(pixel: vec2<i32>, here: vec3<f32>, to_eye: vec3<f32>) -> vec3<f32> {
    let r = place_of(pixel + vec2<i32>(1, 0)) - here;
    let l = here - place_of(pixel - vec2<i32>(1, 0));
    let u = place_of(pixel - vec2<i32>(0, 1)) - here;
    let d = here - place_of(pixel + vec2<i32>(0, 1));
    let across = select(l, r, dot(r, r) < dot(l, l) && dot(r, r) > 0.0 || dot(l, l) == 0.0);
    let along = select(d, u, dot(u, u) < dot(d, d) && dot(u, u) > 0.0 || dot(d, d) == 0.0);
    let n = cross(across, along);
    let size = length(n);
    if (size <= 0.0) { return to_eye; }
    return n / size * select(-1.0, 1.0, dot(n, to_eye) >= 0.0);
}
fn toward_eye(here: vec3<f32>) -> vec3<f32> {
    if (params.forward.w > 0.5) { return -params.forward.xyz; }
    return -normalize(here);
}

@fragment
fn openness(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let half_pixel = vec2<i32>(position.xy);
    let pixel = half_pixel * 2;
    let depth = depth_at(pixel);
    if (depth >= 1.0) { return vec4<f32>(1.0, 1.0, 0.0, 1.0); }
    let here = place(pixel, depth);
    let to_eye = toward_eye(here);
    let n = normal_at(pixel, here, to_eye);
    // A little off the surface, against its own rounding.
    let start = here + n * length(here) * 0.0005;
    let reach = params.right.w;
    let w = dot(vec4<f32>(params.to_clip[0].w, params.to_clip[1].w, params.to_clip[2].w, params.to_clip[3].w), vec4<f32>(here, 1.0));
    let up_row = vec3<f32>(params.to_clip[0].y, params.to_clip[1].y, params.to_clip[2].y);
    let reach_pixels = min(reach * length(up_row) * params.size.y * 0.5 / max(w, 1e-4), params.size.y * 0.3);
    if (reach_pixels < 1.5) { return vec4<f32>(1.0, depth, 0.0, 1.0); }
    // Every pixel of 4 by 4 looks another way; `fade` puts them together.
    let cell = vec2<u32>(half_pixel) & vec2<u32>(3u);
    let turn = f32((cell.x * 5u + cell.y * 7u + (cell.x ^ cell.y) * 3u) % 16u) / 16.0;
    let shift = f32((cell.x * 11u + cell.y * 3u) % 16u) / 16.0;
    let slices = i32(params.steps.x);
    let steps = i32(params.steps.y);
    var open = 0.0;
    for (var s = 0; s < slices; s++) {
        let angle = (f32(s) + turn) * PI / f32(slices);
        let way = vec2<f32>(cos(angle), sin(angle));
        let direction = params.right.xyz * way.x + params.up.xyz * way.y;
        let across = direction - to_eye * dot(direction, to_eye);
        let axis = normalize(cross(across, to_eye));
        let flat = n - axis * dot(n, axis);
        let flat_length = max(length(flat), 1e-5);
        let cos_n = clamp(dot(flat, to_eye) / flat_length, 0.0, 1.0);
        let angle_n = sign(dot(across, flat)) * acos(cos_n);
        let low = vec2<f32>(cos(angle_n + PI * 0.5), cos(angle_n - PI * 0.5));
        var horizon = low;
        for (var i = 0; i < steps; i++) {
            let t = (f32(i) + shift) / f32(steps);
            // Closer together near the pixel.
            let far = 1.0 + t * t * reach_pixels;
            let offset = vec2<i32>(round(vec2<f32>(way.x, -way.y) * far));
            for (var side = 0; side < 2; side++) {
                let there = select(pixel - offset, pixel + offset, side == 0);
                if (any(there < vec2<i32>(0)) || any(there >= vec2<i32>(params.size.xy))) { continue; }
                let other_depth = depth_at(there);
                if (other_depth >= 1.0) { continue; }
                let to = place(there, other_depth) - start;
                let distance = length(to);
                let near = clamp((1.0 - distance / reach) * 1.6, 0.0, 1.0);
                let height = mix(low[side], dot(to / max(distance, 1e-5), to_eye), near);
                horizon[side] = max(horizon[side], height);
            }
        }
        let h0 = -acos(clamp(horizon.y, -1.0, 1.0));
        let h1 = acos(clamp(horizon.x, -1.0, 1.0));
        let sin_n = sin(angle_n);
        let arc0 = (cos_n + 2.0 * h0 * sin_n - cos(2.0 * h0 - angle_n)) * 0.25;
        let arc1 = (cos_n + 2.0 * h1 * sin_n - cos(2.0 * h1 - angle_n)) * 0.25;
        open += flat_length * (arc0 + arc1);
    }
    // Far things count for less than they shade; this makes up for it.
    open = pow(clamp(open / f32(slices), 0.03, 1.0), 1.5);
    return vec4<f32>(open, depth, 0.0, 1.0);
}

// Alpha comes in as the share of ambient light and goes out as how much of all
// light is missing.
@fragment
fn fade(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let pixel = vec2<i32>(position.xy);
    let depth = depth_at(pixel);
    if (depth >= 1.0) { return vec4<f32>(0.0); }
    let here = place(pixel, depth);
    let n = normal_at(pixel, here, toward_eye(here));
    let same = length(here) * 0.004 + params.right.w * 0.05;
    let first = (pixel - 1) / 2 - 1;
    let last = vec2<i32>(params.size.zw) - 1;
    var sum = 0.0;
    var total = 0.0;
    for (var i = 0; i < 16; i++) {
        let at = clamp(first + vec2<i32>(i & 3, i >> 2u), vec2<i32>(0), last);
        let found = textureLoad(opened, at, 0).xy;
        if (found.y >= 1.0) { continue; }
        let off = abs(dot(place(at * 2, found.y) - here, n)) / same;
        let weight = max(1.0 - off, 0.0) + 1e-4;
        sum += found.x * weight;
        total += weight;
    }
    if (total <= 0.0) { return vec4<f32>(0.0); }
    return vec4<f32>(0.0, 0.0, 0.0, clamp((1.0 - sum / total) * params.up.w, 0.0, 1.0));
}

@fragment
fn darken() -> @location(0) vec4<f32> {
    return vec4<f32>(0.0, 0.0, 0.0, 1.0);
}
