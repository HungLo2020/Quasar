// GPU frustum culling: one thread per draw record writes its indirect
// arguments, with instance_count 0 for culled records. Draw order is the
// record order, so culling never reorders geometry. Face-direction groups
// that cannot face the camera are culled too.

struct CullRecord {
    // w: face group (0 any direction, else face index + 1, faces in
    // -X +X -Y +Y -Z +Z order), as bits
    min: vec4<f32>,
    // w: layer index, as bits
    max: vec4<f32>,
    // x: base vertex, y: index count, z: instance, w: grid
    draw: vec4<u32>,
};
struct GridData {
    model: mat4x4<f32>,
    look: vec4<f32>,
    light: vec4<u32>,
};
struct Planes {
    planes: array<vec4<f32>, 6>,
    // x: record count, y: plane count, z: layers whose face groups are
    // skipped when they cannot face the camera (bit per layer)
    info: vec4<u32>,
    // where the camera's lines of sight come from; w 0: the way to it, for
    // parallel ones
    eye: vec4<f32>,
};
struct DrawArgs {
    index_count: u32,
    instance_count: u32,
    first_index: u32,
    base_vertex: i32,
    first_instance: u32,
};

@group(0) @binding(0) var<storage, read> records: array<CullRecord>;
@group(0) @binding(1) var<storage, read> grids: array<GridData>;
@group(0) @binding(2) var<uniform> frustum: Planes;
@group(0) @binding(3) var<storage, read_write> args: array<DrawArgs>;

@compute @workgroup_size(64)
fn cull(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = id.x;
    if (i >= frustum.info.x) {
        return;
    }
    let r = records[i];
    let model = grids[r.draw.w].model;
    var inside = true;
    for (var p = 0u; p < frustum.info.y; p++) {
        let plane = frustum.planes[p];
        var any_in = false;
        for (var c = 0u; c < 8u; c++) {
            let local = vec3<f32>(
                select(r.min.x, r.max.x, (c & 1u) != 0u),
                select(r.min.y, r.max.y, (c & 2u) != 0u),
                select(r.min.z, r.max.z, (c & 4u) != 0u),
            );
            let world = (model * vec4<f32>(local, 1.0)).xyz;
            if (dot(plane.xyz, world) + plane.w >= 0.0) {
                any_in = true;
                break;
            }
        }
        if (!any_in) {
            inside = false;
            break;
        }
    }
    let facing = bitcast<u32>(r.min.w);
    let layer = bitcast<u32>(r.max.w);
    if (inside && facing != 0u && (frustum.info.z & (1u << layer)) != 0u) {
        // It can see a +axis group only from beyond the group's lowest plane
        // on that axis, a -axis group only from below its highest.
        let face = facing - 1u;
        let positive = (face & 1u) == 1u;
        var normal = model[face / 2u].xyz;
        var corner = r.max.xyz;
        if (positive) {
            corner = r.min.xyz;
        } else {
            normal = -normal;
        }
        let world = (model * vec4<f32>(corner, 1.0)).xyz;
        inside = dot(normal, frustum.eye.xyz - world * frustum.eye.w) > 0.0;
    }
    var out: DrawArgs;
    out.index_count = r.draw.y;
    out.instance_count = select(0u, 1u, inside);
    out.first_index = 0u;
    out.base_vertex = i32(r.draw.x);
    out.first_instance = r.draw.z;
    args[i] = out;
}
