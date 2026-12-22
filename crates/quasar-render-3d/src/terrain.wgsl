// Terrain squares, after `lighting.wgsl` (group 0). Each instance is one
// square of 32 by 32 cells whose points are in a slot of the atlas.
struct Ground { color: vec4<f32>, look: vec4<f32> }
struct Frame {
    view_projection: mat4x4<f32>,
    // Where the terrain is, and how high the eye is above its ground.
    place: vec4<f32>,
    eye: vec4<f32>,
    // Kinds of ground, seconds.
    info: vec4<f32>,
    amounts: array<vec4<f32>, 2>,
    // color rgb, picture layer (-1 none); size, shine, bumps.
    grounds: array<Ground, 8>,
}
struct Square {
    // Corner (x, z), the width of a cell, how deep the skirt hangs.
    corner: vec4<f32>,
    // From where on it turns into the parent, where it is done, how much it
    // is at least, whether there is a parent.
    turns: vec4<f32>,
    // Atlas corners: its own, the parent's.
    slots: vec4<u32>,
    // Its corner in the parent's points.
    inside: vec4<f32>,
}
@group(1) @binding(0) var<uniform> frame: Frame;
@group(1) @binding(1) var<storage, read> squares: array<Square>;
@group(1) @binding(2) var heights: texture_2d<f32>;
@group(1) @binding(3) var facing: texture_2d<f32>;
@group(1) @binding(4) var layers_a: texture_2d<f32>;
@group(1) @binding(5) var layers_b: texture_2d<f32>;
@group(1) @binding(6) var between: sampler;
@group(1) @binding(7) var pictures: texture_2d_array<f32>;
@group(1) @binding(8) var repeating: sampler;

struct Out {
    @builtin(position) clip: vec4<f32>,
    @location(0) position: vec3<f32>,
    @location(1) grid: vec2<f32>,
    @location(2) turned: f32,
    @location(3) @interpolate(flat) square: u32,
}

const POINTS: u32 = 33u;

fn height_at(slot: vec2<u32>, p: vec2<u32>) -> f32 {
    return textureLoad(heights, slot + p, 0).r;
}

@vertex fn vs(@builtin(vertex_index) index: u32, @builtin(instance_index) instance: u32) -> Out {
    let s = squares[instance];
    var p = vec2<u32>(index % POINTS, index / POINTS);
    var drop = 0.0;
    if index >= POINTS * POINTS {
        // The skirt: the four edges once more, further down.
        let k = index - POINTS * POINTS;
        let along = k % POINTS;
        switch k / POINTS {
            case 0u: { p = vec2<u32>(along, 0u); }
            case 1u: { p = vec2<u32>(32u, along); }
            case 2u: { p = vec2<u32>(32u - along, 32u); }
            default: { p = vec2<u32>(0u, 32u - along); }
        }
        drop = 1.0;
    }
    let flat_place = s.corner.xy + vec2<f32>(p) * s.corner.z;
    let away = length(vec3<f32>(flat_place - frame.eye.xz, frame.place.w));
    var turned = 0.0;
    var height = height_at(s.slots.xy, p);
    if s.turns.w > 0.5 {
        turned = max(clamp((away - s.turns.x) / (s.turns.y - s.turns.x), 0.0, 1.0), s.turns.z);
        let inside = vec2<u32>(s.inside.xy);
        let low = height_at(s.slots.zw, inside + p / 2u);
        let high = height_at(s.slots.zw, inside + (p + 1u) / 2u);
        height = mix(height, (low + high) * 0.5, turned);
    }
    // Only where sizes meet can there be a gap. Elsewhere it would be seen
    // through holes.
    drop *= select(0.0, s.corner.w, turned > 0.0);
    var out: Out;
    out.position = vec3<f32>(flat_place.x, height - drop, flat_place.y) + frame.place.xyz;
    out.clip = frame.view_projection * vec4<f32>(out.position, 1.0);
    out.grid = vec2<f32>(p);
    out.turned = turned;
    out.square = instance;
    return out;
}

// Whether there is a hole in the cell.
fn hole(in: Out) -> bool {
    let cell = min(vec2<u32>(in.grid), vec2<u32>(31u));
    return textureLoad(facing, squares[in.square].slots.xy + cell, 0).a > 0.5;
}

@fragment fn fs_depth(in: Out) {
    if hole(in) { discard; }
}

// The same as `patchy` in quasar-terrain.
fn wave(x: f32, z: f32) -> f32 { return (sin(x) + sin(z)) * 0.25 + 0.5; }
fn patchy(amount: f32, x: f32, z: f32) -> f32 {
    if amount >= 1.0 { return 1.0; }
    let noise = wave(x * 0.071 + z * 0.043, z * 0.083 - x * 0.037) * 0.6
        + wave(x * 0.31 - z * 0.17, z * 0.29 + x * 0.21) * 0.4;
    return clamp((amount * 1.4 - noise) / 0.4, 0.0, 1.0);
}

fn value_noise(p: vec2<f32>) -> f32 {
    let i = floor(p); let f = p - i; let w = f * f * (3.0 - 2.0 * f);
    let a = cookie_hash(i); let b = cookie_hash(i + vec2<f32>(1.0, 0.0));
    let c = cookie_hash(i + vec2<f32>(0.0, 1.0)); let d = cookie_hash(i + vec2<f32>(1.0, 1.0));
    return mix(mix(a, b, w.x), mix(c, d, w.x), w.y);
}

struct Seen { place: vec3<f32>, dx: vec3<f32>, dy: vec3<f32>, sides: vec3<f32>, away: f32 }

fn picture_once(layer: i32, scale: f32, s: Seen) -> vec3<f32> {
    let p = s.place * scale; let dx = s.dx * scale; let dy = s.dy * scale;
    var color = vec3<f32>(0.0);
    // Laid on from above, and from the sides where it is steep.
    if s.sides.y > 0.0 { color += s.sides.y * textureSampleGrad(pictures, repeating, p.xz, layer, dx.xz, dy.xz).rgb; }
    if s.sides.x > 0.0 { color += s.sides.x * textureSampleGrad(pictures, repeating, p.zy, layer, dx.zy, dy.zy).rgb; }
    if s.sides.z > 0.0 { color += s.sides.z * textureSampleGrad(pictures, repeating, p.xy, layer, dx.xy, dy.xy).rgb; }
    return color;
}

fn ground_color(k: i32, s: Seen) -> vec3<f32> {
    let g = frame.grounds[k];
    if g.color.a < -0.5 { return chosen_color(g.color.rgb); }
    let layer = i32(g.color.a);
    let scale = 1.0 / g.look.x;
    var color = picture_once(layer, scale, s);
    // From afar a larger copy hides that it repeats.
    let far = smoothstep(6.0, 40.0, s.away * scale) * 0.75;
    if far > 0.0 { color = mix(color, picture_once(layer, scale * 0.173, s), far); }
    return color * chosen_color(g.color.rgb);
}

@fragment fn fs(in: Out) -> @location(0) vec4<f32> {
    let dx = dpdx(in.position); let dy = dpdy(in.position);
    let s = squares[in.square];
    let size = vec2<f32>(textureDimensions(facing));
    let own = (vec2<f32>(s.slots.xy) + in.grid + 0.5) / size;
    if hole(in) { discard; }
    var normal = textureSampleLevel(facing, between, own, 0.0).xyz;
    var a = textureSampleLevel(layers_a, between, own, 0.0);
    var b = textureSampleLevel(layers_b, between, own, 0.0);
    if in.turned > 0.0 {
        let parent = (vec2<f32>(s.slots.zw) + s.inside.xy + in.grid * 0.5 + 0.5) / size;
        normal = mix(normal, textureSampleLevel(facing, between, parent, 0.0).xyz, in.turned);
        a = mix(a, textureSampleLevel(layers_a, between, parent, 0.0), in.turned);
        b = mix(b, textureSampleLevel(layers_b, between, parent, 0.0), in.turned);
    }
    normal = normalize(normal * 2.0 - 1.0);
    var layers = array<f32, 8>(a.x, a.y, a.z, a.w, b.x, b.y, b.z, b.w);
    let local = in.position - frame.place.xyz;

    var seen: Seen;
    seen.place = local; seen.dx = dx; seen.dy = dy;
    seen.away = length(in.position - lighting.eye.xyz);
    var sides = max(abs(normal) - 0.25, vec3<f32>(0.0));
    sides = sides * sides * sides;
    seen.sides = sides / (sides.x + sides.y + sides.z);

    // What covers all of the rest hides it: begin there.
    let count = i32(frame.info.x);
    var first = 0;
    for (var k = 1; k < count; k++) {
        layers[k] *= patchy(frame.amounts[k / 4][k % 4], local.x, local.z);
        if layers[k] >= 0.996 { first = k; }
    }
    var color = ground_color(first, seen);
    var look = frame.grounds[first].look.yz;
    for (var k = first + 1; k < count; k++) {
        var part = layers[k];
        if part < 0.004 { continue; }
        let next = ground_color(k, seen);
        // Bright bits come through first, so that edges look grown.
        let light = dot(next, vec3<f32>(0.3, 0.6, 0.1)) - dot(color, vec3<f32>(0.3, 0.6, 0.1));
        part = clamp(part + (light * 3.0 + value_noise(local.xz * 3.1) - 0.5) * part * (1.0 - part) * 2.0, 0.0, 1.0);
        color = mix(color, next, part);
        look = mix(look, frame.grounds[k].look.yz, part);
    }
    // Large and small spots, so that no hillside is one flat color.
    let spots = value_noise(local.xz * 0.021) * 0.5 + value_noise(local.xz * 0.13) * 0.3
        + value_noise(local.xz * 1.7) * 0.2 * (1.0 - smoothstep(60.0, 200.0, seen.away));
    color *= 0.82 + 0.36 * spots;

    var bumpy = normal;
    let bumps = look.y * (1.0 - smoothstep(20.0, 90.0, seen.away));
    if bumps > 0.0 {
        let h = dot(color, vec3<f32>(0.3, 0.6, 0.1)) * bumps * 0.5;
        let r1 = cross(dy, normal); let r2 = cross(normal, dx);
        let det = dot(dx, r1);
        let slope = sign(det) * (dpdx(h) * r1 + dpdy(h) * r2);
        bumpy = safe_normal(abs(det) * normal - slope);
    }
    let shine = look.x;
    let specular = vec4<f32>(vec3<f32>(shine), 8.0 + shine * 90.0);
    let shading = select(1.0, 2.0, shine > 0.004);
    let lit = lit_color(color, bumpy, normal, in.position, shading, specular, true);
    let color_out = apply_fog(lit, in.position);
    return vec4<f32>(color_out, solid_alpha());
}
