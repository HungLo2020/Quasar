// Picks what a view shows of a `MeshScene`, and which version of each mesh.
// One thread per thing. `MeshScene::pick` does the same on the CPU, but for
// what is hidden.

struct Sight {
    view_projection: mat4x4<f32>,
    planes: array<vec4<f32>, 6>,
    // w: 0 for parallel lines of sight
    eye: vec4<f32>,
    // x: pixels of a unit, one unit away; y: how many pixels a version may be
    // off; zw: size of the picture
    picture: vec4<f32>,
    // x: how many things there are, y: what is wanted
    info: vec4<u32>,
}
struct Thing {
    center: vec3<f32>,
    radius: f32,
    scale: f32,
    kind: u32,
    is: u32,
    unused: u32,
}
struct Kind {
    low: vec3<f32>,
    first_batch: u32,
    high: vec3<f32>,
    // How many things each version has room for.
    room: u32,
    errors: array<vec4<f32>, 2>,
    first_shown: u32,
    simpler: u32,
    unused: vec2<u32>,
}
struct Instance {
    view_projection: mat4x4<f32>,
    model: mat4x4<f32>,
    material: array<vec4<f32>, 6>,
}

@group(0) @binding(0) var<storage, read> things: array<Thing>;
@group(0) @binding(1) var<storage, read> kinds: array<Kind>;
@group(0) @binding(2) var<storage, read_write> args: array<atomic<u32>>;
@group(0) @binding(3) var<storage, read_write> shown: array<u32>;
@group(0) @binding(4) var<uniform> sight: Sight;
// 1 for what was not hidden the last time.
@group(0) @binding(5) var<storage, read_write> seen: array<u32>;
@group(0) @binding(6) var<storage, read> instances: array<Instance>;
@group(0) @binding(7) var furthest: texture_2d<f32>;

// `Thing::is`
const CASTS: u32 = 1u;
const CLOSED: u32 = 2u;
// `Sight::info.y`: only what casts shadows; only what was seen the last time;
// the rest, unless it is hidden; nothing closed around the eye.
const ONLY_CASTERS: u32 = 1u;
const SEEN_BEFORE: u32 = 2u;
const REST: u32 = 4u;
const NOT_AROUND: u32 = 8u;
const NOTHING: u32 = 0xffffffffu;
// Rounding can put a box this much further away than what is drawn of it.
const ROOM: f32 = 1e-6;
// A box reaches over at most this many texels each way.
const TEXELS: i32 = 4;

fn wants(what: u32) -> bool {
    return (sight.info.y & what) != 0u;
}

fn is_around_eye(model: mat4x4<f32>, kind: Kind) -> bool {
    let x = model[0].xyz;
    let y = model[1].xyz;
    let z = model[2].xyz;
    let sides = mat3x3<f32>(cross(y, z), cross(z, x), cross(x, y));
    let at = (sight.eye.xyz - model[3].xyz) * sides / dot(x, sides[0]);
    return all(at > kind.low) && all(at < kind.high);
}

// Whether all of its box is hidden, or outside of the picture.
fn is_hidden(model: mat4x4<f32>, kind: Kind, hides: bool) -> bool {
    let into = sight.view_projection * model;
    var near = 1e30;
    var first = vec2<f32>(1e30);
    var last = vec2<f32>(-1e30);
    for (var i = 0u; i < 8u; i++) {
        let corner = select(kind.low, kind.high, (vec3<u32>(i) & vec3<u32>(1u, 2u, 4u)) != vec3<u32>(0u));
        let at = into * vec4<f32>(corner, 1.0);
        if at.w <= 0.0 {
            return false;
        }
        near = min(near, at.z / at.w);
        let place = at.xy / at.w;
        first = min(first, place);
        last = max(last, place);
    }
    if any(first > vec2<f32>(1.0)) || any(last < vec2<f32>(-1.0)) {
        return true;
    }
    if !hides {
        return false;
    }
    // From the left upper corner on.
    let size = sight.picture.zw;
    let top = (vec2<f32>(first.x, -last.y) * 0.5 + 0.5) * size;
    let bottom = (vec2<f32>(last.x, -first.y) * 0.5 + 0.5) * size;
    let end = size - 1.0;
    // Texels of the first level have two pixels each way.
    var start = vec2<i32>(clamp(floor(top - 0.1), vec2<f32>(0.0), end)) / 2;
    var stop = vec2<i32>(clamp(floor(bottom + 0.1), vec2<f32>(0.0), end)) / 2;
    let levels = i32(textureNumLevels(furthest));
    var level = 0;
    while any(stop - start >= vec2<i32>(TEXELS)) {
        level++;
        if level == levels {
            return false;
        }
        start /= 2;
        stop /= 2;
    }
    for (var y = start.y; y <= stop.y; y++) {
        for (var x = start.x; x <= stop.x; x++) {
            if textureLoad(furthest, vec2<i32>(x, y), level).r + ROOM >= near {
                return false;
            }
        }
    }
    return true;
}

@compute @workgroup_size(64)
fn cull(@builtin(global_invocation_id) id: vec3<u32>, @builtin(num_workgroups) groups: vec3<u32>) {
    let i = id.x + id.y * groups.x * 64u;
    if i >= sight.info.x {
        return;
    }
    let thing = things[i];
    var shows = thing.kind != NOTHING;
    if wants(ONLY_CASTERS) {
        shows = shows && (thing.is & CASTS) != 0u;
    }
    for (var p = 0u; p < 6u && shows; p++) {
        shows = dot(sight.planes[p].xyz, thing.center) + sight.planes[p].w >= -thing.radius;
    }
    let was_seen = seen[i] != 0u;
    if wants(SEEN_BEFORE) && !was_seen {
        return;
    }
    if shows {
        let kind = kinds[thing.kind];
        let model = instances[i].model;
        shows = !is_hidden(model, kind, wants(REST));
        if wants(NOT_AROUND) && (thing.is & CLOSED) != 0u {
            shows = shows && !is_around_eye(model, kind);
        }
    }
    if wants(REST) {
        seen[i] = select(0u, 1u, shows);
        shows = shows && !was_seen;
    }
    if !shows {
        return;
    }
    let kind = kinds[thing.kind];
    var pixels = sight.picture.x * thing.scale;
    if sight.eye.w > 0.0 {
        // Large enough for any version to be off too much.
        pixels /= max(distance(thing.center, sight.eye.xyz) - thing.radius, 1e-6);
    }
    var version = 0u;
    while version < kind.simpler
        && kind.errors[version / 4u][version % 4u] * pixels <= sight.picture.y {
        version++;
    }
    let place = atomicAdd(&args[(kind.first_batch + version) * 5u + 1u], 1u);
    shown[kind.first_shown + version * kind.room + place] = i;
}
