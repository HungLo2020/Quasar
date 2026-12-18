// GPU-driven props: draw with instance data pulled from storage through
// the visible-slot list written by props_cull.wgsl (or the CPU).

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

struct Frame {
    view_projection: mat4x4<f32>,
    // Direction toward the light (xyz), intensity (w).
    light: vec4<f32>,
    // Light colour (rgb), encode sRGB (w > 0.5).
    light_color: vec4<f32>,
    ambient: vec4<f32>,
    // Fog colour (rgb) and density (w).
    fog: vec4<f32>,
    eye: vec4<f32>,
};

@group(0) @binding(0) var<uniform> frame: Frame;
@group(0) @binding(1) var<storage, read> draw_instances: array<Instance>;
@group(0) @binding(2) var<storage, read> draw_visible: array<u32>;

struct VertexIn {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
};

struct VertexOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) normal: vec3<f32>,
    @location(1) color: vec4<f32>,
    @location(2) world: vec3<f32>,
};

@vertex
fn vs(v: VertexIn, @builtin(instance_index) slot: u32) -> VertexOut {
    let inst = draw_instances[draw_visible[slot]];
    let p = vec4<f32>(v.position, 1.0);
    let world = vec3<f32>(dot(inst.r0, p), dot(inst.r1, p), dot(inst.r2, p));
    let n = vec3<f32>(
        dot(inst.r0.xyz, v.normal),
        dot(inst.r1.xyz, v.normal),
        dot(inst.r2.xyz, v.normal),
    );
    var out: VertexOut;
    out.clip = frame.view_projection * vec4<f32>(world, 1.0);
    out.normal = n;
    out.color = inst.color;
    out.world = world;
    return out;
}

fn encode_srgb(c: vec3<f32>) -> vec3<f32> {
    let lo = c * 12.92;
    let hi = 1.055 * pow(max(c, vec3<f32>(0.0)), vec3<f32>(1.0 / 2.4)) - 0.055;
    return select(hi, lo, c <= vec3<f32>(0.0031308));
}

@fragment
fn fs(in: VertexOut) -> @location(0) vec4<f32> {
    let n = normalize(in.normal);
    let diffuse = max(dot(n, normalize(frame.light.xyz)), 0.0) * frame.light.w;
    var rgb = in.color.rgb * (frame.ambient.rgb + frame.light_color.rgb * diffuse);
    let d = distance(in.world, frame.eye.xyz);
    let fog = 1.0 - exp(-frame.fog.w * d);
    rgb = mix(rgb, frame.fog.rgb, clamp(fog, 0.0, 1.0));
    if (frame.light_color.w > 0.5) {
        rgb = encode_srgb(rgb);
    }
    return vec4<f32>(rgb, in.color.a);
}
