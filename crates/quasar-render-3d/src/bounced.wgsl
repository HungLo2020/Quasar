// Follows light around a scene, for a grid of points, after
// `FULL_LIGHTING_WGSL` (Majercik et al., "Dynamic Diffuse Global Illumination
// with Ray-Traced Irradiance Fields"). `look` sends rays out from some points,
// and `mix_light` and `mix_distance` mix what they find into what the points
// know. `lighting.bounce` has where the points are, a level with points further
// apart below the one before in each picture.
struct Node { min: vec3<f32>, first: u32, max: vec3<f32>, count: u32 }
// Rows of the matrix from the world into the shape. `color.w`: 1 if both sides
// are lit, 2 if it blocks light, 4 if the matrix mirrors, and 8 times its place
// in `glowing`, from 1; `glow.w`: its box.
struct Thing { inside: array<vec4<f32>, 3>, color: vec4<f32>, glow: vec4<f32> }
struct Look {
    // Rows of the turn the rays have this time.
    turn: array<vec4<f32>, 3>,
    // How many things there are, how many of them glow, and a number that is
    // another each time.
    info: vec4<f32>,
    // The balls around things that glow, and which things they are.
    glowing: array<vec4<f32>, MAX_GLOWING>,
    glowing_things: array<vec4<u32>, MAX_GLOWING / 4>,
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
@group(0) @binding(10) var<storage, read_write> kept_light: array<vec2<u32>>;
@group(0) @binding(11) var<storage, read_write> kept_distance: array<u32>;
@group(0) @binding(12) var light_out: texture_storage_2d<rgba16float, write>;
@group(0) @binding(13) var distance_out: texture_storage_2d<rgba16float, write>;

const RAYS: u32 = 64u; // and `DEEPEST`, how many boxes are in each other
// Rays towards things that glow, and what is found for each point: the light
// along all rays, and the ways of the last ones.
const AIMED: u32 = 4u;
const FOUND: u32 = 72u;
// Most shadows looked for where a ray ends.
const SHADOWS: u32 = 4u;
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
    if (looking.info.x < 0.5) { return hit; }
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
    let inside = smoothstep(-0.49, -0.25, bounced_edge(bounced_levels() - 1, position));
    let here = bounced(position, n, n);
    return mix(sky_light(n) * lighting.indirect.y, here.rgb, inside);
}

// Numbers from 0 to 1 without a pattern (Jarzynski and Olano, "Hash Functions
// for GPU Rendering").
var<private> chance: u32;
fn seed(position: vec3<f32>) {
    let bits = bitcast<vec3<u32>>(position);
    chance = bits.x * 73856093u ^ bits.y * 19349663u ^ bits.z * 83492791u ^ bitcast<u32>(looking.info.z);
}
fn random() -> f32 {
    chance = chance * 747796405u + 2891336453u;
    let word = ((chance >> ((chance >> 28u) + 4u)) ^ chance) * 277803737u;
    return f32(((word >> 22u) ^ word) >> 8u) / 16777216.0;
}

struct Arriving { light: vec3<f32>, l: vec3<f32>, far: f32 }
// The light of one lamp, if nothing is in the way.
fn arriving_from(i: i32, position: vec3<f32>, n: vec3<f32>) -> Arriving {
    let light = lighting.lights[i];
    var l = -light.directionRange.xyz;
    var part = 1.0;
    var far = 1e5;
    if (light.positionKind.w > 0.5) {
        part = light_attenuation(light, position, &l);
        far = length(light.positionKind.xyz - position);
    }
    part *= dot(n, l) * light.colorIntensity.a;
    if (part <= 1e-4) { part = 0.0; }
    return Arriving(light.colorIntensity.rgb * part, l, far);
}
fn is_shaded(position: vec3<f32>, from_lamp: Arriving) -> bool {
    return meet(position, from_lamp.l, from_lamp.far, true).far < from_lamp.far;
}
fn arriving(position: vec3<f32>, n: vec3<f32>) -> vec3<f32> {
    var sum = earlier(position, n);
    var all = 0.0;
    var reaching = 0u;
    let count = i32(lighting.info.x);
    for (var i = 0; i < count; i++) {
        let much = brightness(arriving_from(i, position, n).light);
        all += much;
        reaching += select(0u, 1u, much > 0.0);
    }
    if (reaching == 0u) { return sum; }
    // Shadows of all lamps that shine here, or of a few that stand in for all
    // of them: bright ones more often.
    let few = reaching <= SHADOWS;
    seed(position);
    var next = random();
    var before = 0.0;
    for (var i = 0; i < count; i++) {
        let from_lamp = arriving_from(i, position, n);
        let much = brightness(from_lamp.light);
        if (much <= 0.0) { continue; }
        before += much;
        var counts = 1.0;
        if (!few) {
            let picked = max(ceil(before / all * f32(SHADOWS) - next), 0.0);
            if (picked < 0.5) { continue; }
            next += picked;
            counts = picked * all / (much * f32(SHADOWS));
        }
        if (is_shaded(position, from_lamp)) { continue; }
        sum += from_lamp.light * counts;
    }
    return sum;
}

// A ray towards something that glows, as seen from `start`: which one, how much
// its light counts, and the way.
struct Aimed { thing: i32, share: f32, way: vec3<f32> }
// How much of all around the ball around something takes up, or 0 where it is
// so close that other rays find it.
fn ball_seen(at: u32, start: vec3<f32>) -> f32 {
    let ball = looking.glowing[at];
    let to = ball.xyz - start;
    let part = ball.w * ball.w / max(dot(to, to), 1e-12);
    if (part > 0.25) { return 0.0; }
    return 0.5 * part / (1.0 + sqrt(1.0 - part));
}
fn glowing_thing(at: u32) -> u32 { return looking.glowing_things[at >> 2u][at & 3u]; }
fn aimed(ray: u32, start: vec3<f32>) -> Aimed {
    var out = Aimed(-1, 0.0, vec3<f32>(0.0, 1.0, 0.0));
    let count = u32(looking.info.y);
    var all = 0.0;
    for (var i = 0u; i < count; i++) { all += ball_seen(i, start) * brightness(things[glowing_thing(i)].glow.rgb); }
    if (all <= 0.0) { return out; }
    seed(start);
    let at = (f32(ray) + random()) / f32(AIMED) * all;
    chance += ray * 9781u;
    var before = 0.0;
    for (var i = 0u; i < count; i++) {
        let seen = ball_seen(i, start);
        let much = seen * brightness(things[glowing_thing(i)].glow.rgb);
        if (much <= 0.0) { continue; }
        before += much;
        out.thing = i32(glowing_thing(i));
        // Light evenly from everywhere would count as 1: four times the part
        // of all around, since half of that is behind the surface and the rest
        // slants.
        out.share = 4.0 * seen * all / (much * f32(AIMED));
        out.way = looking.glowing[i].xyz - start;
        if (before >= at) {
            // Anywhere in the cone.
            let ahead = safe_normal(out.way);
            let up = 1.0 - random() * 2.0 * seen;
            let around = random() * 6.2831853;
            let side = safe_normal(cross(ahead, select(vec3<f32>(1.0, 0.0, 0.0), vec3<f32>(0.0, 1.0, 0.0), abs(ahead.x) > 0.7)));
            let wide = sqrt(max(1.0 - up * up, 0.0));
            out.way = safe_normal(ahead * up + (side * cos(around) + cross(ahead, side) * sin(around)) * wide);
            break;
        }
    }
    return out;
}

// Which slot of its level a point has, and its level.
fn slot(point: vec4<f32>) -> vec4<i32> {
    let high = i32(lighting.bounce[0].z);
    let at = vec3<i32>(point.xyz);
    return vec4<i32>(at.xy, at.z % high, at.z / high);
}
fn spacing(slot: vec4<i32>) -> f32 { return lighting.bounce[1 + slot.w * 2].w; }
fn middle(slot: vec4<i32>) -> vec3<f32> {
    let dims = vec3<i32>(lighting.bounce[0].xyz);
    let cell = (slot.xyz - vec3<i32>(lighting.bounce[2 + slot.w * 2].xyz) + dims) % dims;
    return lighting.bounce[1 + slot.w * 2].xyz + vec3<f32>(cell) * spacing(slot);
}
// Evenly all around, turned another way each time.
fn way(i: u32) -> vec3<f32> {
    let y = 1.0 - (2.0 * f32(i) + 1.0) / f32(RAYS);
    let around = f32(i) * 2.39996323;
    let r = sqrt(max(1.0 - y * y, 0.0));
    let v = vec3<f32>(cos(around) * r, y, sin(around) * r);
    return vec3<f32>(dot(looking.turn[0].xyz, v), dot(looking.turn[1].xyz, v), dot(looking.turn[2].xyz, v));
}

// `RAYS` and `AIMED` together.
@compute @workgroup_size(68)
fn look(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_index) i: u32) {
    let start = middle(slot(listed[group.x]));
    if (i >= RAYS) {
        let ray = aimed(i - RAYS, start);
        var glow = vec3<f32>(0.0);
        if (ray.thing >= 0) {
            let hit = meet(start, ray.way, 1e5, false);
            if (hit.far < 1e5 && hit.thing == u32(ray.thing)) { glow = things[hit.thing].glow.rgb * ray.share; }
        }
        found[group.x * FOUND + i] = vec4<f32>(glow, 0.0);
        found[group.x * FOUND + i + AIMED] = vec4<f32>(ray.way, 0.0);
        return;
    }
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
            light = thing.color.rgb * arriving(at + n * off, n);
            // Rays towards it find the glow of what looks small from here.
            let glowing = flags >> 3u;
            if (glowing == 0u || ball_seen(max(glowing, 1u) - 1u, start) <= 0.0) { light += thing.glow.rgb; }
        }
    }
    found[group.x * FOUND + i] = vec4<f32>(min(light, vec3<f32>(256.0)), far);
}

fn place_of(slot: vec4<i32>) -> i32 {
    let dims = vec3<i32>(lighting.bounce[0].xyz);
    return slot.x + dims.x * (slot.y + dims.y * (slot.z + dims.z * slot.w));
}
// Where its part of a picture begins, if that is `size` wide.
fn corner(slot: vec4<i32>, size: i32) -> vec2<i32> {
    let dims = vec3<i32>(lighting.bounce[0].xyz);
    return vec2<i32>(slot.x + slot.y * dims.x, slot.z + slot.w * dims.z) * size;
}

@compute @workgroup_size(8, 8)
fn mix_light(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_id) id: vec3<u32>) {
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
            let ray = found[group.x * FOUND + i];
            if (ray.w < 0.0) { behind++; continue; }
            let part = max(dot(way(i), n), 0.0);
            sum += ray.rgb * part;
            total += part;
        }
        var glow = vec3<f32>(0.0);
        for (var i = RAYS; i < RAYS + AIMED; i++) {
            let ray = group.x * FOUND + i;
            glow += min(found[ray].rgb, vec3<f32>(256.0)) * max(dot(found[ray + AIMED].xyz, n), 0.0);
        }
        // One that sees many things from behind is in something.
        let sound = select(1.0, 0.0, behind * 4 > i32(RAYS));
        let old = vec4<f32>(unpack2x16float(kept_light[at].x), unpack2x16float(kept_light[at].y));
        now = mix(old, vec4<f32>(sum / max(total, 1e-4) + glow, sound), point.w);
    }
    kept_light[at] = vec2<u32>(pack2x16float(now.xy), pack2x16float(now.zw));
    textureStore(light_out, corner(slot, 8) + vec2<i32>(id.xy), now);
}

@compute @workgroup_size(16, 16)
fn mix_distance(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_id) id: vec3<u32>) {
    let point = listed[group.x];
    let slot = slot(point);
    let n = normalize(octa_way(octa_pixel(vec2<f32>(id.xy) + 0.5, 16.0)));
    var now = vec2<f32>(0.0);
    let at = u32(place_of(slot)) * 256u + id.x + id.y * 16u;
    if (point.w >= 0.0) {
        var sum = vec2<f32>(0.0);
        var total = 0.0;
        for (var i = 0u; i < RAYS; i++) {
            let ray = found[group.x * FOUND + i];
            let part = pow(max(dot(way(i), n), 0.0), 40.0);
            if (part < 1e-6) { continue; }
            // In steps between points; closer than it is where the point sees the
            // wrong side.
            let far = min(select(ray.w, -ray.w * 0.2, ray.w < 0.0) / spacing(slot), 2.0);
            sum += vec2<f32>(far, far * far) * part;
            total += part;
        }
        now = unpack2x16float(kept_distance[at]);
        if (total > 1e-6) { now = mix(now, sum / total, point.w); }
    }
    kept_distance[at] = pack2x16float(now);
    textureStore(distance_out, corner(slot, 16) + vec2<i32>(id.xy), vec4<f32>(now, 0.0, 1.0));
}
