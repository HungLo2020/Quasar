//! A ready-made vertex format for colored block light.
use crate::VoxelVertexFormat;
use quasar_voxel_mesh::Quad;

/// A format for worlds with colored block light, 96 bytes per quad:
/// full-precision positions, texture coordinates in 1/256 steps, and red,
/// green, blue and sky light with ambient occlusion at each corner (from
/// `Quad::fine_shade`; mesh with `VertexShade::fine`). Where block light
/// outshines the sky it colors what it falls on.
///
/// Fragment programs get the four light levels in `custom`.
pub fn colored_light_format() -> VoxelVertexFormat {
    /// 32-bit words per quad.
    const WORDS: u32 = 24;
    let wgsl = r#"
const CUSTOM_READS_CELLS: bool = true;

fn custom_vertex(quad: u32, corner: u32, instance: u32) -> VertexOutput {
    let base = quad * 24u;
    let at = base + corner * 3u;
    let position = vec3<f32>(
        bitcast<f32>(geometry[at]),
        bitcast<f32>(geometry[at + 1u]),
        bitcast<f32>(geometry[at + 2u]),
    );
    let normal = unpack4x8snorm(geometry[base + 12u]).xyz;
    var out = place(instance, position, normal);
    let uv = geometry[base + 13u + corner];
    out.uv = vec2<f32>(f32(uv & 0xffffu), f32(uv >> 16u)) / 256.0 - 64.0;
    out.material0 = geometry[base + 17u];
    out.material1 = out.material0;
    // Red, green, blue and sky light, 0..1.
    var light = unpack4x8unorm(geometry[base + 18u + corner]);
    let cells = has_cell_light(instance);
    if (cells) {
        let across = base + ((corner + 2u) % 4u) * 3u;
        let opposite = place(instance, vec3<f32>(
            bitcast<f32>(geometry[across]),
            bitcast<f32>(geometry[across + 1u]),
            bitcast<f32>(geometry[across + 2u]),
        ), normal);
        light = cell_light(instance, inside_quad(out.local, opposite.local), out.normal).light;
    }
    let ao = unpack4x8unorm(geometry[base + 22u]);
    out.ao = ao[corner];
    let block = max(light.r, max(light.g, light.b));
    out.light = vec2<f32>(block, light.a);
    let tint = unpack_tint(geometry[base + 23u]);
    // Light per cell gets its color where it is drawn.
    var hue = vec3<f32>(1.0);
    if (!cells) { hue = light_hue(light, grid_look(out.grid).y); }
    out.tint = vec4<f32>(tint.rgb * hue, tint.a);
    out.custom = light;
    return out;
}
"#;
    VoxelVertexFormat::new(WORDS, wgsl, |quad: &Quad, words: &mut Vec<u32>| {
        let shade = quad.fine_shade();
        // A flipped quad splits along its other diagonal: start one corner on.
        let start = usize::from(quad.flipped);
        let corner = |i: usize| (i + start) % 4;
        for i in 0..4 {
            let p = quad.positions[corner(i)];
            words.extend([p.x.to_bits(), p.y.to_bits(), p.z.to_bits()]);
        }
        let snorm = |v: f32| u32::from((v.clamp(-1.0, 1.0) * 127.0).round() as i8 as u8);
        let n = quad.normal;
        words.push(snorm(n.x) | (snorm(n.y) << 8) | (snorm(n.z) << 16));
        for i in 0..4 {
            let uv = quad.uv[corner(i)];
            // Fixed point, 1/256 steps over -64..192 tiles.
            let fixed = |v: f32| ((v + 64.0) * 256.0).round().clamp(0.0, 65535.0) as u32;
            words.push(fixed(uv.x) | (fixed(uv.y) << 16));
        }
        words.push(quad.material);
        let unorm = |level: f32| (level / 15.0 * 255.0).round().clamp(0.0, 255.0) as u32;
        for i in 0..4 {
            let l = shade.light[corner(i)];
            words
                .push(unorm(l[0]) | (unorm(l[1]) << 8) | (unorm(l[2]) << 16) | (unorm(l[3]) << 24));
        }
        let mut ao = 0;
        for i in 0..4 {
            ao |= ((shade.ao[corner(i)].clamp(0.0, 1.0) * 255.0).round() as u32) << (8 * i);
        }
        words.push(ao);
        words.push(quad.tint);
    })
}
