// Quasar voxel pipelines: vertex pulling for packed quads, model vertices
// and smooth vertices; lighting through the shared render-3d module.
// Quads are indexed: `vertex` is four times the quad plus the corner (0 to
// 3); a quad's triangles are 0 1 2 and 0 2 3 unless a pass changes them.
// Prepended at build time: diagnostic directive, LIGHTING_WGSL, WGSL_FORMATS.

struct Instance {
    origin: vec3<f32>,
    scale: f32,
    grid: u32,
    flags: u32,
    // Light per cell: the first word plus one (0: only baked light), and
    // the cells along the chunk's edge.
    light: u32,
    light_edge: u32,
};
struct GridData {
    model: mat4x4<f32>,
    // The grid's own look, if w is not 0: ao strength, sky brightness and
    // minimum light; w is 2 where no shadows fall on it.
    look: vec4<f32>,
};
struct MaterialRecord {
    layer: u32,
    flags: u32,
    cutoff: f32,
    scale: f32,
    tint: vec4<f32>,
    emissive: vec4<f32>,
};
struct Frame {
    view_projection: mat4x4<f32>,
    // x: ao strength, y: voxel light on, z: sky brightness, w: shading model
    shading: vec4<f32>,
    // rgb: specular, a: shininess
    specular: vec4<f32>,
    // rgb: fog colour, a: fog enabled (fog itself is applied from the
    // shared lighting header)
    fog_color: vec4<f32>,
    // x: fog start, y: fog end, z: minimum light, w: undecoded colours
    fog_range: vec4<f32>,
};

// Set per pipeline: 0 opaque, 1 cutout, 2 translucent.
override LAYER: f32 = 0.0;

@group(0) @binding(0) var material_images: texture_2d_array<f32>;
@group(0) @binding(1) var material_sampler: sampler;
@group(0) @binding(2) var<storage, read> materials: array<MaterialRecord>;
@group(0) @binding(7) var<storage, read> instances: array<Instance>;
@group(0) @binding(8) var<storage, read> geometry: array<u32>;
@group(0) @binding(9) var<uniform> frame: Frame;
@group(0) @binding(10) var<storage, read> grids: array<GridData>;
@group(0) @binding(11) var<storage, read> cell_lights: array<u32>;

struct VertexOutput {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) position: vec3<f32>,
    @location(3) @interpolate(flat) material0: u32,
    @location(4) @interpolate(flat) material1: u32,
    @location(5) blend: f32,
    @location(6) ao: f32,
    @location(7) light: vec2<f32>,
    @location(8) tint: vec4<f32>,
    @location(9) local: vec3<f32>,
    @location(10) @interpolate(flat) smooth_surface: u32,
    // Free for game vertex formats and fragment programs; zero by default.
    @location(11) custom: vec4<f32>,
    @location(12) @interpolate(flat) custom_flat: vec4<u32>,
    // Which of `grids` it is of.
    @location(13) @interpolate(flat) grid: u32,
    @location(14) @interpolate(flat) instance: u32,
};

// How a grid looks: ao strength, sky brightness, minimum light, and 0 where
// no shadows fall on it.
fn grid_look(grid: u32) -> vec4<f32> {
    let own = grids[grid].look;
    if (own.w > 0.5) {
        return vec4<f32>(own.xyz, select(0.0, 1.0, own.w < 1.5));
    }
    return vec4<f32>(frame.shading.x, frame.shading.z, frame.fog_range.z, 1.0);
}

fn place(instance_index: u32, local: vec3<f32>, normal: vec3<f32>) -> VertexOutput {
    let instance = instances[instance_index];
    let model = grids[instance.grid].model;
    let voxel = instance.origin + local * instance.scale;
    let world = model * vec4<f32>(voxel, 1.0);
    var out: VertexOutput;
    out.clip = frame.view_projection * world;
    out.position = world.xyz;
    out.normal = normalize((model * vec4<f32>(normal, 0.0)).xyz);
    out.local = voxel;
    out.tint = vec4<f32>(1.0);
    out.blend = 0.0;
    out.smooth_surface = 0u;
    out.uv = vec2<f32>(0.0);
    out.material0 = 0u;
    out.material1 = 0u;
    out.ao = 1.0;
    out.light = vec2<f32>(0.0, 1.0);
    out.custom = vec4<f32>(0.0);
    out.custom_flat = vec4<u32>(0u);
    out.grid = instance.grid;
    out.instance = instance_index;
    return out;
}

// The word of a cell (a LightBrick): 7 bits each of red, green, blue and sky
// light, and a top bit where light doesn't get in. Cells run from -1 to edge.
fn cell_light_word(first: u32, edge: i32, cell: vec3<i32>) -> u32 {
    let c = clamp(cell + 1, vec3<i32>(0), vec3<i32>(edge + 1));
    return cell_lights[first + u32(c.x + (c.y + c.z * (edge + 2)) * (edge + 2))];
}

fn unpack_cell_light(word: u32) -> vec4<f32> {
    let v = vec4<u32>(word, word >> 7u, word >> 14u, word >> 21u) & vec4<u32>(127u);
    return vec4<f32>(v) / 127.0;
}

// Whether the instance has light per cell.
fn has_cell_light(instance_index: u32) -> bool {
    return instances[instance_index].light != 0u;
}

// Red, green, blue and sky light (0..1) on a surface from the cells before
// it: the average of the open ones around the point half a cell out along
// the normal. On a face of a block that is the smooth light a mesher bakes.
// `voxel` is a VertexOutput's `local`; `normal` is in world space.
fn cell_light(instance_index: u32, voxel: vec3<f32>, normal: vec3<f32>) -> vec4<f32> {
    let instance = instances[instance_index];
    let first = instance.light - 1u;
    let edge = i32(instance.light_edge);
    let model = grids[instance.grid].model;
    let n = normalize(normal * mat3x3<f32>(model[0].xyz, model[1].xyz, model[2].xyz));
    let q = (voxel - instance.origin) / instance.scale + n * 0.5 - 0.5;
    var base = floor(q + 0.001);
    var f = max(q - base, vec3<f32>(0.0));
    f = select(f, vec3<f32>(0.0), f < vec3<f32>(0.002));
    let low = vec3<i32>(base);
    // Which of the eight cells are open, and which is the nearest.
    var words: array<u32, 8>;
    for (var i = 0; i < 8; i++) {
        words[i] = cell_light_word(first, edge, low + vec3<i32>(i & 1, (i >> 1u) & 1, i >> 2u));
    }
    let nearest = i32(f.x > 0.5) + 2 * i32(f.y > 0.5) + 4 * i32(f.z > 0.5);
    var sum = vec4<f32>(0.0);
    var total = 0.0;
    for (var i = 0; i < 8; i++) {
        let far = vec3<f32>(f32(i & 1), f32((i >> 1u) & 1), f32(i >> 2u));
        let w3 = mix(1.0 - f, f, far);
        let w = w3.x * w3.y * w3.z;
        if (w <= 0.0 || (words[i] >> 31u) != 0u) { continue; }
        // Not round a corner between two walls.
        let away = i ^ nearest;
        if (away == 3 || away == 5 || away == 6) {
            let a = away & -away;
            if ((words[nearest ^ a] >> 31u) != 0u && (words[i ^ a] >> 31u) != 0u) { continue; }
        }
        sum += unpack_cell_light(words[i]) * w;
        total += w;
    }
    if (total <= 0.0) {
        // In the middle of solid cells: what a lamp there gives off.
        return unpack_cell_light(words[nearest]);
    }
    return sum / total;
}

// A point just inside a quad from its corner at `corner`, with `opposite`
// across from it (both a VertexOutput's `local`). The corner itself is as
// near to the cells before the quad as to those beside it.
fn inside_quad(corner: vec3<f32>, opposite: vec3<f32>) -> vec3<f32> {
    let d = opposite - corner;
    return corner + d * (0.004 / max(length(d), 0.004));
}

// Puts light per cell into a vertex, where its chunk has it, as it is at
// `at` (in the space of `local`).
fn with_cell_light(v: VertexOutput, at: vec3<f32>) -> VertexOutput {
    var out = v;
    if (has_cell_light(v.instance)) {
        let light = cell_light(v.instance, at, v.normal);
        out.light = vec2<f32>(max(light.r, max(light.g, light.b)), light.a);
    }
    return out;
}

// Red, green, blue and sky light (0..1) on the spot being drawn, from the
// chunk's light per cell or baked into its geometry (white block light then).
// `normal` is the side that is seen, in world space.
fn surface_light(in: VertexOutput, normal: vec3<f32>) -> vec4<f32> {
    if (has_cell_light(in.instance)) {
        return cell_light(in.instance, in.local, normal);
    }
    return vec4<f32>(in.light.xxx, in.light.y);
}

// The color of block light where it outshines the sky, white elsewhere.
fn light_hue(light: vec4<f32>, sky: f32) -> vec3<f32> {
    let block = max(light.r, max(light.g, light.b));
    var hue = vec3<f32>(1.0);
    if (block > 0.001) { hue = light.rgb / block; }
    let weight = clamp((block - light.a * sky) * 3.0, 0.0, 1.0);
    return mix(vec3<f32>(1.0), hue, weight);
}

fn unpack_tint(t: u32) -> vec4<f32> {
    return vec4<f32>(f32(t & 255u), f32((t >> 8u) & 255u), f32((t >> 16u) & 255u), f32(t >> 24u)) / 255.0;
}

@vertex
fn vs_packed(@builtin(vertex_index) vertex: u32, @builtin(instance_index) instance: u32) -> VertexOutput {
    return vertex_packed(vertex, instance);
}

// Also called by pass programs' vertex wrappers (entry points can't be).
fn vertex_packed(vertex: u32, instance: u32) -> VertexOutput {
    let quad = vertex / 4u;
    let w0 = geometry[quad * 3u];
    // The top bit asks for the other diagonal: start one corner on.
    let corner = (vertex + (w0 >> 31u)) % 4u;
    let v = qv_packed_quad_vertex(w0, geometry[quad * 3u + 1u], geometry[quad * 3u + 2u], corner);
    var out = place(instance, v.position, v.normal);
    out.uv = v.uv;
    out.material0 = v.material;
    out.material1 = v.material;
    out.ao = v.ao;
    out.light = v.light;
    if (!has_cell_light(instance)) { return out; }
    let across = qv_packed_quad_vertex(w0, geometry[quad * 3u + 1u], geometry[quad * 3u + 2u], (corner + 2u) % 4u);
    return with_cell_light(out, inside_quad(out.local, place(instance, across.position, v.normal).local));
}

@vertex
fn vs_model(@builtin(vertex_index) vertex: u32, @builtin(instance_index) instance: u32) -> VertexOutput {
    return vertex_model(vertex, instance);
}

// Also called by pass programs' vertex wrappers (entry points can't be).
fn vertex_model(vertex: u32, instance: u32) -> VertexOutput {
    let base = vertex * 5u;
    let v = qv_model_vertex(geometry[base], geometry[base + 1u], geometry[base + 2u], geometry[base + 3u], geometry[base + 4u]);
    var out = place(instance, v.position, v.normal);
    out.uv = v.uv;
    out.material0 = v.material;
    out.material1 = v.material;
    out.ao = v.ao;
    out.light = v.light;
    out.tint = unpack_tint(geometry[base + 4u]);
    if (!has_cell_light(instance)) { return out; }
    let other = (vertex ^ 2u) * 5u;
    let across = qv_model_vertex(geometry[other], geometry[other + 1u], geometry[other + 2u], geometry[other + 3u], geometry[other + 4u]);
    return with_cell_light(out, inside_quad(out.local, place(instance, across.position, v.normal).local));
}

// Quads in the game's VoxelVertexFormat; `custom_vertex` is appended
// after this file by the renderer.
@vertex
fn vs_custom(@builtin(vertex_index) vertex: u32, @builtin(instance_index) instance: u32) -> VertexOutput {
    return vertex_custom(vertex, instance);
}

// Also called by pass programs' vertex wrappers (entry points can't be).
fn vertex_custom(vertex: u32, instance: u32) -> VertexOutput {
    let out = custom_vertex(vertex / 4u, vertex % 4u, instance);
    if (!has_cell_light(instance)) { return out; }
    let across = custom_vertex(vertex / 4u, (vertex + 2u) % 4u, instance);
    return with_cell_light(out, inside_quad(out.local, across.local));
}

@vertex
fn vs_smooth(@builtin(vertex_index) vertex: u32, @builtin(instance_index) instance: u32) -> VertexOutput {
    return vertex_smooth(vertex, instance);
}

// Also called by pass programs' vertex wrappers (entry points can't be).
fn vertex_smooth(vertex: u32, instance: u32) -> VertexOutput {
    let base = vertex * 4u;
    let v = qv_smooth_vertex(geometry[base], geometry[base + 1u], geometry[base + 2u], geometry[base + 3u]);
    var out = place(instance, v.position, v.normal);
    out.uv = vec2<f32>(0.0);
    out.material0 = v.material0;
    out.material1 = v.material1;
    out.blend = v.blend;
    out.ao = 1.0;
    out.light = vec2<f32>(0.0, 1.0);
    out.smooth_surface = 1u;
    return with_cell_light(out, out.local);
}

fn sample_material(material: u32, uv: vec2<f32>) -> vec4<f32> {
    let record = materials[material];
    return textureSample(material_images, material_sampler, uv, record.layer) * record.tint;
}

fn triplanar(material: u32, local: vec3<f32>, normal: vec3<f32>) -> vec4<f32> {
    let record = materials[material];
    let p = local * record.scale;
    var w = abs(normal);
    w = w / max(w.x + w.y + w.z, 1e-5);
    let x = textureSample(material_images, material_sampler, p.zy, record.layer);
    let y = textureSample(material_images, material_sampler, p.xz, record.layer);
    let z = textureSample(material_images, material_sampler, p.xy, record.layer);
    return (x * w.x + y * w.y + z * w.z) * record.tint;
}

// Per-texel emission: `emissive.rgb` scaled by the mask layer when one is
// set (`emissive.w` = layer + 1). Explicit-level sampling keeps it legal in
// non-uniform control flow.
fn emission(material: u32, uv: vec2<f32>, local: vec3<f32>, normal: vec3<f32>, smooth_surface: bool) -> vec3<f32> {
    let record = materials[material];
    if (record.emissive.w < 0.5) {
        return record.emissive.rgb;
    }
    let layer = i32(record.emissive.w - 0.5);
    if (!smooth_surface) {
        return record.emissive.rgb * textureSampleLevel(material_images, material_sampler, uv, layer, 0.0).rgb;
    }
    let p = local * record.scale;
    var w = abs(normal);
    w = w / max(w.x + w.y + w.z, 1e-5);
    let x = textureSampleLevel(material_images, material_sampler, p.zy, layer, 0.0).rgb;
    let y = textureSampleLevel(material_images, material_sampler, p.xz, layer, 0.0).rgb;
    let z = textureSampleLevel(material_images, material_sampler, p.xy, layer, 0.0).rgb;
    return record.emissive.rgb * (x * w.x + y * w.y + z * w.z);
}

@fragment
fn fs_main(in: VertexOutput, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    return shade(in, front);
}

struct GbufferOutput {
    @location(0) color: vec4<f32>,
    @location(1) normal: vec4<f32>,
};

// Colour plus the world-space normal G-buffer (opaque and cutout layers).
@fragment
fn fs_gbuffer(in: VertexOutput, @builtin(front_facing) front: bool) -> GbufferOutput {
    var n = normalize(in.normal);
    if (!front) { n = -n; }
    var out: GbufferOutput;
    out.color = shade(in, front);
    out.normal = vec4<f32>(n, 1.0);
    return out;
}

fn shade(in: VertexOutput, front: bool) -> vec4<f32> {
    var n = normalize(in.normal);
    if (!front) { n = -n; }
    // Sample both paths unconditionally to keep derivatives uniform.
    let flat_colour = sample_material(in.material0, in.uv);
    let smooth0 = triplanar(in.material0, in.local, n);
    let smooth1 = triplanar(in.material1, in.local, n);
    var albedo = flat_colour;
    if (in.smooth_surface == 1u) {
        albedo = mix(smooth0, smooth1, in.blend);
    }
    // Undecoded colours are decoded here where the scene wants linear light.
    let undecoded = frame.fog_range.w > 0.5;
    if (undecoded) { albedo = vec4<f32>(chosen_color(albedo.rgb), albedo.a); }
    albedo = albedo * vec4<f32>(chosen_color(in.tint.rgb), in.tint.a);
    let record = materials[in.material0];
    if ((record.flags & 1u) != 0u && albedo.a < record.cutoff) { discard; }
    let look = grid_look(in.grid);
    let ao = mix(1.0 - look.x, 1.0, in.ao);
    var level_light = 1.0;
    var hue = vec3<f32>(1.0);
    if (frame.shading.y > 0.5) {
        let cells = surface_light(in, n);
        let level = max(max(cells.r, max(cells.g, cells.b)), cells.a * look.y);
        var light = level * level;
        // Colours that stay undecoded are lit as the eye sees it.
        if (undecoded && !decodes_colors()) { light = encode_srgb(vec3<f32>(light)).x; }
        level_light = mix(look.z, 1.0, light);
        hue = light_hue(cells, look.y);
    }
    let base = albedo.rgb * ao * level_light * hue;
    var result = lit_color(base, n, n, in.position, frame.shading.w, frame.specular, look.w > 0.5);
    var glow = emission(in.material0, in.uv, in.local, n, in.smooth_surface == 1u);
    if (undecoded) { glow = chosen_color(glow); }
    result += glow;
    ambient_share *= brightness(result - glow) / max(brightness(result), 1e-5);
    result = apply_fog(result, in.position);
    if (output_srgb()) { result = encode_srgb(result); }
    var alpha = albedo.a;
    if (LAYER < 1.5) { alpha = solid_alpha(); }
    return vec4<f32>(result, alpha);
}

// Outline boxes for picking and placement previews: 12 edges, 24 vertices.
struct OverlayBox {
    min: vec4<f32>,
    max: vec4<f32>,
    color: vec4<f32>,
    grid: vec4<u32>,
};
@group(1) @binding(0) var<storage, read> boxes: array<OverlayBox>;

struct LineOutput {
    @builtin(position) clip: vec4<f32>,
    @location(0) color: vec4<f32>,
};

@vertex
fn vs_overlay(@builtin(vertex_index) vertex: u32) -> LineOutput {
    let b = boxes[vertex / 24u];
    let e = vertex % 24u;
    // Edge endpoints as corner bit patterns (x, y, z).
    let corners = array<u32, 24>(0u, 1u, 2u, 3u, 4u, 5u, 6u, 7u, 0u, 2u, 1u, 3u, 4u, 6u, 5u, 7u, 0u, 4u, 1u, 5u, 2u, 6u, 3u, 7u);
    let c = corners[e];
    let p = vec3<f32>(
        select(b.min.x, b.max.x, (c & 1u) != 0u),
        select(b.min.y, b.max.y, (c & 2u) != 0u),
        select(b.min.z, b.max.z, (c & 4u) != 0u),
    );
    let world = grids[b.grid.x].model * vec4<f32>(p, 1.0);
    var out: LineOutput;
    out.clip = frame.view_projection * world;
    out.color = b.color;
    return out;
}

@fragment
fn fs_overlay(in: LineOutput) -> @location(0) vec4<f32> {
    var c = chosen_color(in.color.rgb);
    if (output_srgb()) { c = encode_srgb(c); }
    return vec4<f32>(c, in.color.a);
}
