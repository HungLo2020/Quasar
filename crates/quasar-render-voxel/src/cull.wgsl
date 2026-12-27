// Culls the clusters of draws: one thread per listed draw writes the draws of
// what the camera can see of it. Clusters that follow each other stay one draw,
// and nothing changes places. `cull.rs` does the same on the CPU.

struct Cluster {
    min: vec3<f32>,
    // its first quad in the page, or first index for smooth geometry
    first: u32,
    max: vec3<f32>,
    // quads or indices, and from bit 29 on what it is: 0 quads facing any way,
    // 1 to 6 facing -X +X -Y +Y -Z +Z, 7 smooth geometry
    count: u32,
};
// One listed draw, in the shape of `DrawArgs`.
struct Listed {
    index_count: u32,
    clusters: u32,
    first_cluster: u32,
    base_vertex: i32,
    instance: u32,
};
struct Instance {
    origin: vec3<f32>,
    scale: f32,
    grid: u32,
    user: u32,
    light: u32,
    light_edge: u32,
};
struct GridData {
    model: mat4x4<f32>,
    look: vec4<f32>,
    light: vec4<u32>,
};
struct Sight {
    planes: array<vec4<f32>, 6>,
    // where the camera's lines of sight come from; w 0: the way to it, for
    // parallel ones
    eye: vec4<f32>,
    // x: listed draws, y: whether clusters that face away are left out
    info: vec4<u32>,
};
struct DrawArgs {
    index_count: u32,
    instance_count: u32,
    first_index: u32,
    base_vertex: i32,
    first_instance: u32,
};

@group(0) @binding(0) var<storage, read> clusters: array<Cluster>;
@group(0) @binding(1) var<storage, read> listed: array<Listed>;
// Where the draws of each listed one go, up to those of the next. The highest
// bit: its program culls back faces.
@group(0) @binding(2) var<storage, read> slots: array<u32>;
@group(0) @binding(3) var<storage, read> instances: array<Instance>;
@group(0) @binding(4) var<storage, read> grids: array<GridData>;
@group(0) @binding(5) var<uniform> sight: Sight;
@group(0) @binding(6) var<storage, read_write> args: array<DrawArgs>;

const SMOOTH: u32 = 7u;
const SLOT: u32 = 0x7fffffffu;

@compute @workgroup_size(64)
fn cull(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = id.x;
    if (i >= sight.info.x) {
        return;
    }
    var slot = slots[i] & SLOT;
    let end = slots[i + 1u] & SLOT;
    if (slot == end) {
        return;
    }
    let draw = listed[i];
    let model = grids[instances[draw.instance].grid].model;
    // The planes and the eye in the numbers of the boxes.
    let into = transpose(model);
    var planes = sight.planes;
    for (var p = 0u; p < 6u; p++) {
        planes[p] = into * planes[p];
    }
    let skips_facing = sight.info.y != 0u && slots[i] > SLOT;
    let from_eye = sight.eye.xyz - model[3].xyz * sight.eye.w;
    let eye = from_eye * mat3x3<f32>(model[0].xyz, model[1].xyz, model[2].xyz);
    let cell = dot(model[0].xyz, model[0].xyz) * sight.eye.w;

    var open = DrawArgs();
    var next = 0u;
    for (var c = 0u; c < draw.clusters; c++) {
        let cluster = clusters[draw.first_cluster + c];
        let kind = cluster.count >> 29u;
        let count = cluster.count & 0x1fffffffu;
        var seen = true;
        for (var p = 0u; p < 6u; p++) {
            // The corner that is furthest inside.
            let corner = select(cluster.min, cluster.max, planes[p].xyz >= vec3<f32>(0.0));
            seen = seen && dot(planes[p].xyz, corner) + planes[p].w >= 0.0;
        }
        if (skips_facing && kind != 0u && kind != SMOOTH) {
            // It can see a +axis cluster only from beyond the lowest plane of
            // it, a -axis one only from below the highest.
            let axis = (kind - 1u) / 2u;
            if (kind % 2u == 0u) {
                seen = seen && eye[axis] > cluster.min[axis] * cell;
            } else {
                seen = seen && eye[axis] < cluster.max[axis] * cell;
            }
        }
        if (!seen) {
            continue;
        }
        if (open.index_count > 0u && (cluster.first == next || slot + 1u == end)) {
            // The last one goes over what isn't seen.
            open.index_count += (cluster.first + count - next) * 6u;
        } else {
            if (open.index_count > 0u) {
                args[slot] = open;
                slot++;
            }
            if (kind == SMOOTH) {
                open = DrawArgs(count, 1u, cluster.first, draw.base_vertex, draw.instance);
            } else {
                open = DrawArgs(count * 6u, 1u, 0u, i32(cluster.first * 4u), draw.instance);
            }
        }
        next = cluster.first + count;
    }
    if (open.index_count > 0u) {
        args[slot] = open;
        slot++;
    }
    for (; slot < end; slot++) {
        args[slot] = DrawArgs();
    }
}
