// GPU-driven props: cull (frustum, cell visibility, distance LOD) into
// per-batch indirect draws, then draw with instance data pulled from storage.

struct Instance {
    // Affine transform rows (row-major 3x4).
    r0: vec4<f32>,
    r1: vec4<f32>,
    r2: vec4<f32>,
    color: vec4<f32>,
    // World-space bounding sphere: centre and radius.
    sphere: vec4<f32>,
    // kind, cell, unused, unused
    tags: vec4<u32>,
};

struct Kind {
    // LOD count, first batch, unused, unused
    info: vec4<u32>,
    // Furthest distance each LOD draws at (up to four).
    distance: vec4<f32>,
};

struct Cull {
    planes: array<vec4<f32>, 6>,
    eye: vec4<f32>,
    // instance count, use cells (0/1), unused, unused
    info: vec4<u32>,
    // lod scale, unused...
    lod: vec4<f32>,
};

@group(0) @binding(0) var<storage, read> instances: array<Instance>;
@group(0) @binding(1) var<storage, read> kinds: array<Kind>;
@group(0) @binding(2) var<storage, read> cells: array<u32>;
@group(0) @binding(3) var<storage, read_write> args: array<atomic<u32>>;
@group(0) @binding(4) var<storage, read_write> visible: array<u32>;
@group(0) @binding(5) var<uniform> cull_info: Cull;

// Batch b's arguments are args[5b .. 5b+5]: index count, instance count,
// first index, base vertex, first instance (the batch's slot offset).
@compute @workgroup_size(64)
fn cull(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = id.x;
    if (i >= cull_info.info.x) {
        return;
    }
    let inst = instances[i];
    let centre = inst.sphere.xyz;
    let radius = inst.sphere.w;
    for (var p = 0u; p < 6u; p = p + 1u) {
        let plane = cull_info.planes[p];
        if (dot(plane.xyz, centre) + plane.w < -radius) {
            return;
        }
    }
    if (cull_info.info.y != 0u) {
        let cell = inst.tags.y;
        if (cell != 0xffffffffu && (cells[cell / 32u] & (1u << (cell % 32u))) == 0u) {
            return;
        }
    }
    let kind = kinds[inst.tags.x];
    let d = distance(centre, cull_info.eye.xyz) * cull_info.lod.x;
    var lod = 4u;
    for (var l = 0u; l < kind.info.x; l = l + 1u) {
        if (d <= kind.distance[l]) {
            lod = l;
            break;
        }
    }
    if (lod >= kind.info.x) {
        return;
    }
    let batch = kind.info.y + lod;
    let slot = atomicAdd(&args[batch * 5u + 1u], 1u);
    let first = atomicLoad(&args[batch * 5u + 4u]);
    visible[first + slot] = i;
}

