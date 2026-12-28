// Temporal anti-aliasing. After `fullscreen.wgsl`.
struct Frame {
    // Clip space of this frame, without the offset, to that of the last.
    to_before: mat4x4<f32>,
    // xy: the size of the scene in pixels, zw: that of the output
    sizes: vec4<f32>,
    // xy: how far this frame was moved, in pixels of the scene,
    // zw: `lens`, which turns a depth into a distance (zero for none)
    offset: vec4<f32>,
    // x: whether there is a last frame, y: the most it counts for,
    // z: whether something moved by itself, w: how many offsets there are
    history: vec4<f32>,
    // x: 1 for a scene of light, 0 for one of colors
    color: vec4<f32>,
}

@group(0) @binding(0) var scene: texture_2d<f32>;
@group(0) @binding(1) var depths: texture_depth_2d;
// xy: from here to where it was, z: how far away it was, w: whether it moved
@group(0) @binding(2) var motion: texture_2d<f32>;
// rgb: the last result, a: how much was seen for it
@group(0) @binding(3) var last: texture_2d<f32>;
// r: how far away it was, g: for how many frames it still counts as thin
@group(0) @binding(4) var last_place: texture_2d<f32>;
@group(0) @binding(5) var smooth_sampler: sampler;
@group(0) @binding(6) var<uniform> frame: Frame;

struct Resolved {
    @location(0) color: vec4<f32>,
    @location(1) place: vec2<f32>,
}

// In a scene of light, very bright pixels must not outweigh all others.
fn soften(color: vec3<f32>) -> vec3<f32> {
    let c = clamp(color, vec3<f32>(0.0), vec3<f32>(65000.0));
    return c / (1.0 + frame.color.x * max(c.r, max(c.g, c.b)));
}

fn harden(color: vec3<f32>) -> vec3<f32> {
    return color / max(1.0 - frame.color.x * max(color.r, max(color.g, color.b)), 1.0 / 65000.0);
}

fn to_ycocg(c: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(
        dot(c, vec3<f32>(0.25, 0.5, 0.25)),
        dot(c, vec3<f32>(0.5, 0.0, -0.5)),
        dot(c, vec3<f32>(-0.25, 0.5, -0.25)),
    );
}

fn from_ycocg(c: vec3<f32>) -> vec3<f32> {
    let low = c.x - c.z;
    return vec3<f32>(low + c.y, c.x + c.z, low - c.y);
}

fn distance_of(depth: f32) -> f32 {
    if (frame.offset.w == 0.0) { return 1.0; }
    return frame.offset.w / (depth - frame.offset.z);
}

// Where what is at `uv` with this depth was in the last frame, and how far away.
fn before(uv: vec2<f32>, texel: vec2<i32>, depth: f32) -> vec3<f32> {
    if (frame.history.z > 0.5) {
        let moved = textureLoad(motion, texel, 0);
        if (moved.w > 0.5) { return vec3<f32>(uv + moved.xy, moved.z); }
    }
    let clip = vec4<f32>(uv * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0), depth, 1.0);
    let was = frame.to_before * clip;
    if (was.w <= 0.0) { return vec3<f32>(-1.0, -1.0, 0.0); }
    let at = was.xy / was.w * vec2<f32>(0.5, -0.5) + 0.5;
    return vec3<f32>(at, was.w * distance_of(depth));
}

// Catmull-Rom in five reads (after Jimenez), which keeps the picture sharp
// while it is moved again and again.
fn last_color(uv: vec2<f32>) -> vec3<f32> {
    let size = frame.sizes.zw;
    let at = uv * size;
    let middle = floor(at - 0.5) + 0.5;
    let f = at - middle;
    let w0 = f * (-0.5 + f * (1.0 - 0.5 * f));
    let w1 = 1.0 + f * f * (-2.5 + 1.5 * f);
    let w2 = f * (0.5 + f * (2.0 - 1.5 * f));
    let w3 = f * f * (-0.5 + 0.5 * f);
    let w12 = w1 + w2;
    let p0 = (middle - 1.0) / size;
    let p3 = (middle + 2.0) / size;
    let p12 = (middle + w2 / w12) / size;
    let up = vec3<f32>(p12.x, p0.y, w12.x * w0.y);
    let left = vec3<f32>(p0.x, p12.y, w0.x * w12.y);
    let here = vec3<f32>(p12, w12.x * w12.y);
    let right = vec3<f32>(p3.x, p12.y, w3.x * w12.y);
    let down = vec3<f32>(p12.x, p3.y, w12.x * w3.y);
    var sum = vec4<f32>(0.0);
    for (var i = 0; i < 5; i++) {
        var p = here;
        switch i {
            case 0: { p = up; }
            case 1: { p = left; }
            case 2: { p = right; }
            case 3: { p = down; }
            default: {}
        }
        let color = soften(textureSampleLevel(last, smooth_sampler, p.xy, 0.0).rgb);
        sum += vec4<f32>(color, 1.0) * p.z;
    }
    return max(sum.rgb / sum.w, vec3<f32>(0.0));
}

// x: whether what is `wanted` away now was not hidden near `uv` before. Leaves
// and wires come and go from frame to frame, so one pixel says too little.
// y: whether nothing but thin things was in front of it.
fn was_there(uv: vec2<f32>, wanted: f32, thin_now: bool, thin_before: bool) -> vec2<bool> {
    let most = vec2<i32>(frame.sizes.zw) - 1;
    let at = vec2<i32>(uv * frame.sizes.zw);
    var least = 1e9;
    var least_is_thin = false;
    var same = false;
    for (var y = -1; y <= 1; y++) {
        for (var x = -1; x <= 1; x++) {
            let texel = clamp(at + vec2<i32>(x, y), vec2<i32>(0), most);
            let place = textureLoad(last_place, texel, 0);
            let was = place.r;
            same = same || abs(was - wanted) <= 0.1 * wanted;
            if (was < least) {
                least = was;
                least_is_thin = place.g > 0.0;
            }
        }
    }
    let free = least_is_thin || least >= 0.9 * wanted;
    // Something thin may have been missed, or have been seen past.
    let excused = select(thin_before && wanted > least, true, thin_now && free);
    return vec2<bool>(same || excused, free);
}

// Whether what is at `texel` is no wider than that: a wire, a leaf.
fn is_thin(texel: vec2<i32>, depth: f32) -> bool {
    let most = vec2<i32>(frame.sizes.xy) - 1;
    let behind = 1.1 * distance_of(depth);
    var ways = array<vec2<i32>, 4>(
        vec2<i32>(1, 0), vec2<i32>(0, 1), vec2<i32>(1, 1), vec2<i32>(1, -1),
    );
    for (var i = 0; i < 4; i++) {
        let one = textureLoad(depths, clamp(texel + ways[i], vec2<i32>(0), most), 0);
        let other = textureLoad(depths, clamp(texel - ways[i], vec2<i32>(0), most), 0);
        if (min(distance_of(one), distance_of(other)) > behind) { return true; }
    }
    return false;
}

@fragment
fn resolve(in: Fullscreen) -> Resolved {
    let size = frame.sizes.xy;
    let most = vec2<i32>(size) - 1;
    // Where this pixel is in the scene, which was drawn a little off.
    let at = clamp(in.uv * size + frame.offset.xy, vec2<f32>(0.0), size);
    let middle = clamp(vec2<i32>(floor(at)), vec2<i32>(0), most);
    // Pixels of the output to one of the scene.
    let larger = frame.sizes.zw / size;

    var color = vec3<f32>(0.0);
    var weights = 0.0;
    var seen = 0.0;
    var mean = vec3<f32>(0.0);
    var squares = vec3<f32>(0.0);
    var nearest = 2.0;
    var farthest = 0.0;
    var front = middle;
    for (var y = -1; y <= 1; y++) {
        for (var x = -1; x <= 1; x++) {
            let texel = clamp(middle + vec2<i32>(x, y), vec2<i32>(0), most);
            let c = to_ycocg(soften(textureLoad(scene, texel, 0).rgb));
            let away = (vec2<f32>(texel) + 0.5 - at) * larger;
            let weight = exp(-4.0 * dot(away, away));
            color += c * weight;
            weights += weight;
            seen = max(seen, weight);
            mean += c;
            squares += c * c;
            let depth = textureLoad(depths, texel, 0);
            farthest = max(farthest, depth);
            if (depth < nearest) {
                nearest = depth;
                front = texel;
            }
        }
    }
    color /= max(weights, 1e-20);
    mean /= 9.0;
    let spread = sqrt(max(squares / 9.0 - mean * mean, vec3<f32>(0.0)));

    let depth = textureLoad(depths, middle, 0);
    let away = min(distance_of(depth), 60000.0);
    // Frames may miss a thing thinner than a pixel. It is not gone then, so it
    // is left alone until all of the pixel was looked at.
    var thin = 0.0;
    let edge = distance_of(farthest) > 1.1 * distance_of(nearest);
    if (edge && is_thin(front, nearest)) { thin = frame.history.w; }
    var amount = 0.0;
    var keeps = false;
    // Around an edge, all goes with what is in front.
    let place = before(in.uv, front, nearest);
    if (frame.history.x > 0.5 && all(place.xy >= vec2<f32>(0.0)) && all(place.xy <= vec2<f32>(1.0))) {
        let own = before(in.uv, middle, depth);
        let texel = min(vec2<i32>(place.xy * frame.sizes.zw), vec2<i32>(frame.sizes.zw) - 1);
        let was = textureLoad(last_place, texel, 0);
        // Not beside or on something wide in front of it, which would leave its
        // color.
        let covered = (edge && thin == 0.0) || was.r > 1.1 * own.z;
        let still_thin = select(was.g - 1.0, 0.0, covered);
        // A picture from much closer or further away is no help.
        let nearer = own.z / distance_of(depth);
        let alike = nearer > 0.67 && nearer < 1.5;
        let there = was_there(place.xy, min(own.z, 60000.0), thin > 0.0, still_thin > 0.0);
        if (alike && there.x) {
            // What just came out from behind something has some of its color,
            // so the first frame is not kept.
            keeps = there.y && still_thin > 0.0;
            amount = textureSampleLevel(last, smooth_sampler, place.xy, 0.0).a;
            thin = max(thin, still_thin);
            // Each move makes the last picture a little softer, so less of it
            // stays.
            let way = length((place.xy - in.uv) * frame.sizes.zw);
            amount = min(amount, mix(frame.history.y, 4.0, clamp(way * 10.0, 0.0, 1.0)));
        }
    }
    seen = max(seen, 0.01);
    if (amount > 0.0) {
        // Colors that nothing here has any more are pulled to those that are here.
        var was = to_ycocg(last_color(place.xy));
        let room = spread * 1.25 + 1e-4;
        let over = abs(was - mean) / room;
        let most_over = max(over.x, max(over.y, over.z));
        if (!keeps) { was = mean + (was - mean) / max(most_over, 1.0); }
        color = (was * amount + color * seen) / (amount + seen);
    }
    var out: Resolved;
    out.color = vec4<f32>(harden(from_ycocg(color)), min(amount + seen, frame.history.y));
    out.place = vec2<f32>(away, max(thin, 0.0));
    return out;
}

// The result, without how much was seen for it.
@fragment
fn show(in: Fullscreen) -> @location(0) vec4<f32> {
    return vec4<f32>(textureLoad(scene, vec2<i32>(in.position.xy), 0).rgb, 1.0);
}
