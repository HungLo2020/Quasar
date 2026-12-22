// Follows light around a scene, for a grid of points, after
// `FULL_LIGHTING_WGSL` (Majercik et al., "Dynamic Diffuse Global Illumination
// with Ray-Traced Irradiance Fields"). `look` sends rays out from some points,
// and `soak_light` and `soak_distance` mix what they find into what the points
// know. `lighting.bounce` has where the points are.
struct Node { min: vec3<f32>, first: u32, max: vec3<f32>, count: u32 }
// Rows of the matrix from the world into the shape. `color.w`: 1 if both sides
// are lit, 2 if it blocks light, 4 if the matrix mirrors; `glow.w`: its box.
struct Thing { inside: array<vec4<f32>, 3>, color: vec4<f32>, glow: vec4<f32> }
struct Look {
    // Rows of the turn the rays have this time.
    turn: array<vec4<f32>, 3>,
    // How far away anything still counts, how many things there are.
    info: vec4<f32>,
}
@group(0) @binding(0) var<uniform> looking: Look;
@group(0) @binding(1) var<storage, read> nodes: array<Node>;
// The first corner, and the ways to the other two.
@group(0) @binding(2) var<storage, read> triangles: array<array<vec4<f32>, 3>>;
@group(0) @binding(4) var<storage, read> things: array<Thing>;
@group(0) @binding(7) var<storage, read> tops: array<Node>;
// The points to work on, and how much the new light counts: all of it at 1,
// and the point forgets everything below 0.
@group(0) @binding(8) var<storage, read> listed: array<vec4<f32>>;
// Light, and how far away it comes from; that is negative inside of things.
@group(0) @binding(9) var<storage, read_write> found: array<vec4<f32>>;
@group(0) @binding(10) var<storage, read_write> kept_light: array<vec4<f32>>;
@group(0) @binding(11) var<storage, read_write> kept_distance: array<vec2<f32>>;
@group(0) @binding(12) var light_out: texture_storage_2d<rgba16float, write>;
@group(0) @binding(13) var distance_out: texture_storage_2d<rgba16float, write>;

const RAYS: u32 = 64u; // and `DEEPEST`, how many boxes are in each other
const NEVER: f32 = 1e30;

struct Hit { far: f32, triangle: u32, thing: u32, back: bool }

// How far away a box is, or `NEVER`.
fn meets(node: Node, start: vec3<f32>, over: vec3<f32>, far: f32) -> f32 {
    let a = (node.min - start) * over;
    let b = (node.max - start) * over;
    let near = min(a, b);
    let last = max(a, b);
    let enter = max(max(near.x, near.y), max(near.z, 0.0));
    let leave = min(min(last.x, last.y), min(last.z, far));
    return select(NEVER, enter, enter <= leave);
}
fn over(way: vec3<f32>) -> vec3<f32> {
    return 1.0 / select(way, vec3<f32>(1e-20), abs(way) < vec3<f32>(1e-20));
}

var<private> inner: array<u32, DEEPEST>;
var<private> outer: array<u32, DEEPEST>;

// The first triangle that a ray through one shape meets before `hit`.
fn in_shape(root: u32, start: vec3<f32>, way: vec3<f32>, any_will_do: bool, hit: ptr<function, Hit>) -> bool {
    let ways = over(way);
    var left = 0;
    var at = root;
    var better = false;
    if (meets(nodes[root], start, ways, (*hit).far) >= NEVER) { return false; }
    loop {
        let node = nodes[at];
        if (node.count > 0u) {
            for (var i = node.first; i < node.first + node.count; i++) {
                let t = triangles[i];
                let p = cross(way, t[2].xyz);
                let d = dot(t[1].xyz, p);
                if (d == 0.0) { continue; }
                let from_corner = start - t[0].xyz;
                let u = dot(from_corner, p) / d;
                if (u < 0.0 || u > 1.0) { continue; }
                let q = cross(from_corner, t[1].xyz);
                let v = dot(way, q) / d;
                if (v < 0.0 || u + v > 1.0) { continue; }
                let far = dot(t[2].xyz, q) / d;
                if (far <= 0.0 || far >= (*hit).far) { continue; }
                (*hit).far = far;
                (*hit).triangle = i;
                (*hit).back = d < 0.0;
                better = true;
                if (any_will_do) { return true; }
            }
        } else {
            let a = meets(nodes[node.first], start, ways, (*hit).far);
            let b = meets(nodes[node.first + 1u], start, ways, (*hit).far);
            let closer = select(node.first, node.first + 1u, b < a);
            if (min(a, b) < NEVER) {
                if (max(a, b) < NEVER && left < DEEPEST) {
                    inner[left] = node.first + node.first + 1u - closer;
                    left++;
                }
                at = closer;
                continue;
            }
        }
        if (left == 0) { break; }
        left--;
        at = inner[left];
    }
    return better;
}

// What a ray meets first. Looking for shadow, anything that blocks light will
// do.
fn meet(start: vec3<f32>, way: vec3<f32>, far: f32, shadow: bool) -> Hit {
    var hit = Hit(far, 0u, 0u, false);
    if (looking.info.y < 0.5) { return hit; }
    let ways = over(way);
    var left = 0;
    var at = 0u;
    if (meets(tops[0], start, ways, far) >= NEVER) { return hit; }
    loop {
        let node = tops[at];
        if (node.count > 0u) {
            for (var i = node.first; i < node.first + node.count; i++) {
                let thing = things[i];
                if (shadow && (u32(thing.color.w) & 2u) == 0u) { continue; }
                let p = vec4<f32>(start, 1.0);
                let own = vec3<f32>(dot(thing.inside[0], p), dot(thing.inside[1], p), dot(thing.inside[2], p));
                let along = vec3<f32>(dot(thing.inside[0].xyz, way), dot(thing.inside[1].xyz, way), dot(thing.inside[2].xyz, way));
                if (in_shape(bitcast<u32>(thing.glow.w), own, along, shadow, &hit)) {
                    hit.thing = i;
                    if (shadow) { return hit; }
                }
            }
        } else {
            let a = meets(tops[node.first], start, ways, hit.far);
            let b = meets(tops[node.first + 1u], start, ways, hit.far);
            let closer = select(node.first, node.first + 1u, b < a);
            if (min(a, b) < NEVER) {
                if (max(a, b) < NEVER && left < DEEPEST) {
                    outer[left] = node.first + node.first + 1u - closer;
                    left++;
                }
                at = closer;
                continue;
            }
        }
        if (left == 0) { break; }
        left--;
        at = outer[left];
    }
    return hit;
}

// The sky, a little blurred, as bright as its soft light is.
fn sky_seen(way: vec3<f32>) -> vec3<f32> {
    var soft = vec3<f32>(0.0);
    var plain = vec3<f32>(1e-5);
    for (var i = 0; i < 6; i++) {
        var axis = vec3<f32>(0.0);
        axis[i >> 1u] = select(-1.0, 1.0, (i & 1) == 0);
        soft += sky_light(axis);
        plain += surroundings_mirrored(axis, 0, 1.0);
    }
    return surroundings_mirrored(way, 0, 0.5) * soft / plain * lighting.indirect.y;
}

// Light that has bounced here before, or that of the sky outside the grid.
fn earlier(position: vec3<f32>, n: vec3<f32>) -> vec3<f32> {
    let across = (position - lighting.bounce[0].xyz) / lighting.bounce[0].w;
    let edge = min(across, lighting.bounce[1].xyz - 1.0 - across);
    let inside = smoothstep(-0.49, -0.25, min(edge.x, min(edge.y, edge.z)));
    let here = bounced(position, n, n);
    return mix(sky_light(n) * lighting.indirect.y, here.rgb, inside);
}

fn arriving(position: vec3<f32>, n: vec3<f32>) -> vec3<f32> {
    var sum = earlier(position, n);
    for (var i = 0; i < i32(lighting.info.x); i++) {
        let light = lighting.lights[i];
        var l = -light.directionRange.xyz;
        var part = 1.0;
        var far = 1e5;
        if (light.positionKind.w > 0.5) {
            part = light_attenuation(light, position, &l);
            far = length(light.positionKind.xyz - position);
        }
        part *= dot(n, l) * light.colorIntensity.a;
        if (part <= 1e-4) { continue; }
        if (meet(position, l, far, true).far < far) { continue; }
        sum += light.colorIntensity.rgb * part;
    }
    return sum;
}

fn slot(point: vec4<f32>) -> vec3<i32> { return vec3<i32>(point.xyz); }
fn middle(slot: vec3<i32>) -> vec3<f32> {
    let dims = vec3<i32>(lighting.bounce[1].xyz);
    let cell = (slot - vec3<i32>(lighting.bounce[2].xyz) + dims) % dims;
    return lighting.bounce[0].xyz + vec3<f32>(cell) * lighting.bounce[0].w;
}
// Evenly all around, turned another way each time.
fn way(i: u32) -> vec3<f32> {
    let y = 1.0 - (2.0 * f32(i) + 1.0) / f32(RAYS);
    let around = f32(i) * 2.39996323;
    let r = sqrt(max(1.0 - y * y, 0.0));
    let v = vec3<f32>(cos(around) * r, y, sin(around) * r);
    return vec3<f32>(dot(looking.turn[0].xyz, v), dot(looking.turn[1].xyz, v), dot(looking.turn[2].xyz, v));
}

@compute @workgroup_size(64)
fn look(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_index) i: u32) {
    let start = middle(slot(listed[group.x]));
    let toward = way(i);
    let hit = meet(start, toward, 1e5, false);
    var light: vec3<f32>;
    var far = hit.far;
    if (far >= 1e5) {
        light = sky_seen(toward);
    } else {
        let thing = things[hit.thing];
        let flags = u32(thing.color.w);
        let t = triangles[hit.triangle];
        // Normals go back with the matrix there, turned over.
        let own = cross(t[1].xyz, t[2].xyz);
        var n = safe_normal(thing.inside[0].xyz * own.x + thing.inside[1].xyz * own.y + thing.inside[2].xyz * own.z);
        // The other side of a mirrored shape is outside.
        let back = hit.back != ((flags & 4u) != 0u);
        if (dot(n, toward) > 0.0) { n = -n; }
        if (back && (flags & 1u) == 0u) {
            far = -far;
        } else {
            let at = start + toward * far;
            let off = max(max(abs(at.x), max(abs(at.y), abs(at.z))) * 1e-5, 1e-3);
            light = thing.color.rgb * arriving(at + n * off, n) + thing.glow.rgb;
        }
    }
    found[group.x * RAYS + i] = vec4<f32>(min(light, vec3<f32>(256.0)), far);
}

fn place_of(slot: vec3<i32>) -> i32 {
    let dims = vec3<i32>(lighting.bounce[1].xyz);
    return slot.x + dims.x * (slot.y + dims.y * slot.z);
}

@compute @workgroup_size(8, 8)
fn soak_light(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_id) id: vec3<u32>) {
    let point = listed[group.x];
    let slot = slot(point);
    let n = normalize(octa_way(octa_pixel(vec2<f32>(id.xy) + 0.5, 8.0)));
    var now = vec4<f32>(0.0);
    let at = u32(place_of(slot)) * 64u + id.x + id.y * 8u;
    if (point.w >= 0.0) {
        var sum = vec3<f32>(0.0);
        var total = 0.0;
        var behind = 0;
        for (var i = 0u; i < RAYS; i++) {
            let ray = found[group.x * RAYS + i];
            if (ray.w < 0.0) { behind++; continue; }
            let part = max(dot(way(i), n), 0.0);
            sum += ray.rgb * part;
            total += part;
        }
        // One that sees many things from behind is in something.
        let sound = select(1.0, 0.0, behind * 4 > i32(RAYS));
        now = mix(kept_light[at], vec4<f32>(sum / max(total, 1e-4), sound), point.w);
    }
    kept_light[at] = now;
    let corner = vec2<i32>(slot.x + slot.y * i32(lighting.bounce[1].x), slot.z) * 8;
    textureStore(light_out, corner + vec2<i32>(id.xy), now);
}

@compute @workgroup_size(16, 16)
fn soak_distance(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_id) id: vec3<u32>) {
    let point = listed[group.x];
    let slot = slot(point);
    let n = normalize(octa_way(octa_pixel(vec2<f32>(id.xy) + 0.5, 16.0)));
    var now = vec2<f32>(0.0);
    let at = u32(place_of(slot)) * 256u + id.x + id.y * 16u;
    if (point.w >= 0.0) {
        var sum = vec2<f32>(0.0);
        var total = 0.0;
        for (var i = 0u; i < RAYS; i++) {
            let ray = found[group.x * RAYS + i];
            let part = pow(max(dot(way(i), n), 0.0), 40.0);
            if (part < 1e-6) { continue; }
            // Closer than it is where the point sees the wrong side.
            let far = min(select(ray.w, -ray.w * 0.2, ray.w < 0.0), looking.info.x);
            sum += vec2<f32>(far, far * far) * part;
            total += part;
        }
        now = kept_distance[at];
        if (total > 1e-6) { now = mix(now, sum / total, point.w); }
    }
    kept_distance[at] = now;
    let corner = vec2<i32>(slot.x + slot.y * i32(lighting.bounce[1].x), slot.z) * 16;
    textureStore(distance_out, corner + vec2<i32>(id.xy), vec4<f32>(now, 0.0, 1.0));
}
