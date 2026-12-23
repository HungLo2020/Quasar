// What the vertex shaders of meshes share: the bound vertices, normals under
// a model matrix, and colours of vertices. Goes before each of them.
struct Vertex {
    position: vec4<f32>,
    normal: vec4<f32>,
    // xy: texture coordinates, zw: colour (see `vertex_color`)
    uv: vec4<f32>,
}

@group(0) @binding(1) var<storage, read> vertices: array<Vertex>;
// x: first instance of the batch
@group(0) @binding(2) var<uniform> batch: vec4<u32>;

// The inverse transpose of the model's upper 3x3, which keeps normals upright
// under uneven scales.
fn normal_matrix(model: mat4x4<f32>) -> mat3x3<f32> {
    let x = model[0].xyz;
    let y = model[1].xyz;
    let z = model[2].xyz;
    let sides = mat3x3<f32>(cross(y, z), cross(z, x), cross(x, y));
    let determinant = x.x * sides[0].x + x.y * sides[0].y + x.z * sides[0].z;
    return sides * (1.0 / determinant);
}

// Linear RGBA as `pack_vertex_color` packs it: uv.z holds r | g << 8 | b << 16
// as an exact float, uv.w holds alpha + 1 (0 = none).
fn vertex_color(uv: vec4<f32>) -> vec4<f32> {
    if uv.w < 0.5 {
        return vec4<f32>(1.0);
    }
    let packed = u32(uv.z);
    let rgb = vec3<u32>(packed, packed >> 8u, packed >> 16u) & vec3<u32>(255u);
    return vec4<f32>(vec3<f32>(rgb) / 255.0, clamp(uv.w - 1.0, 0.0, 1.0));
}
