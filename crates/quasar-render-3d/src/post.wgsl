// Quasar post-processing: bloom (prefilter, downsample, upsample) and the
// final composite (exposure, bloom, tonemap, grade, vignette, sRGB encode).

struct Params {
    // xy: source texel size, z: bloom threshold, w: soft knee
    a: vec4<f32>,
    // x: exposure, y: bloom intensity, z: tonemap (0 none, 1 reinhard, 2 aces,
    // 3 neutral),
    // w: encode sRGB in shader (1) or write linear (0)
    b: vec4<f32>,
    // x: saturation, y: contrast, z: vignette strength, w: vignette radius
    c: vec4<f32>,
    // rgb: colour tint (gain), w: vignette softness
    d: vec4<f32>,
    // rgb: lift, w: bloom enabled
    e: vec4<f32>,
};

@group(0) @binding(0) var source: texture_2d<f32>;
@group(0) @binding(1) var linear_sampler: sampler;
@group(0) @binding(2) var<uniform> params: Params;
@group(0) @binding(3) var bloom: texture_2d<f32>;

struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn fullscreen(@builtin(vertex_index) index: u32) -> VertexOutput {
    // One oversized triangle covering the viewport.
    let uv = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    var out: VertexOutput;
    out.position = vec4<f32>(uv * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0), 0.0, 1.0);
    out.uv = uv;
    return out;
}

fn sample_source(uv: vec2<f32>) -> vec3<f32> {
    return textureSampleLevel(source, linear_sampler, uv, 0.0).rgb;
}

// 13-tap downsample (Jimenez, "Next Generation Post Processing in Call of
// Duty"), which suppresses fireflies and aliasing when halving resolution.
fn downsample13(uv: vec2<f32>) -> vec3<f32> {
    let t = params.a.xy;
    let a = sample_source(uv + t * vec2<f32>(-2.0, -2.0));
    let b = sample_source(uv + t * vec2<f32>(0.0, -2.0));
    let c = sample_source(uv + t * vec2<f32>(2.0, -2.0));
    let d = sample_source(uv + t * vec2<f32>(-1.0, -1.0));
    let e = sample_source(uv + t * vec2<f32>(1.0, -1.0));
    let f = sample_source(uv + t * vec2<f32>(-2.0, 0.0));
    let g = sample_source(uv);
    let h = sample_source(uv + t * vec2<f32>(2.0, 0.0));
    let i = sample_source(uv + t * vec2<f32>(-1.0, 1.0));
    let j = sample_source(uv + t * vec2<f32>(1.0, 1.0));
    let k = sample_source(uv + t * vec2<f32>(-2.0, 2.0));
    let l = sample_source(uv + t * vec2<f32>(0.0, 2.0));
    let m = sample_source(uv + t * vec2<f32>(2.0, 2.0));
    var result = (d + e + i + j) * 0.125;
    result += (a + b + g + f) * 0.03125;
    result += (b + c + h + g) * 0.03125;
    result += (f + g + l + k) * 0.03125;
    result += (g + h + m + l) * 0.03125;
    return result;
}

@fragment
fn prefilter(in: VertexOutput) -> @location(0) vec4<f32> {
    let color = downsample13(in.uv) * params.b.x;
    // Soft-knee threshold on the brightest channel.
    let threshold = params.a.z;
    let knee = max(threshold * params.a.w, 1e-4);
    let brightness = max(color.r, max(color.g, color.b));
    var soft = clamp(brightness - threshold + knee, 0.0, 2.0 * knee);
    soft = soft * soft / (4.0 * knee + 1e-5);
    let contribution = max(soft, brightness - threshold) / max(brightness, 1e-5);
    return vec4<f32>(color * contribution, 1.0);
}

@fragment
fn downsample(in: VertexOutput) -> @location(0) vec4<f32> {
    return vec4<f32>(downsample13(in.uv), 1.0);
}

// 3x3 tent filter; the pipeline blends additively into the larger level.
@fragment
fn upsample(in: VertexOutput) -> @location(0) vec4<f32> {
    let t = params.a.xy;
    var sum = sample_source(in.uv) * 4.0;
    sum += (sample_source(in.uv + vec2<f32>(-t.x, 0.0)) + sample_source(in.uv + vec2<f32>(t.x, 0.0))
        + sample_source(in.uv + vec2<f32>(0.0, -t.y)) + sample_source(in.uv + vec2<f32>(0.0, t.y))) * 2.0;
    sum += sample_source(in.uv + vec2<f32>(-t.x, -t.y)) + sample_source(in.uv + vec2<f32>(t.x, -t.y))
        + sample_source(in.uv + vec2<f32>(-t.x, t.y)) + sample_source(in.uv + vec2<f32>(t.x, t.y));
    return vec4<f32>(sum / 16.0, 1.0);
}

fn aces(x: vec3<f32>) -> vec3<f32> {
    // Narkowicz's fitted ACES curve.
    let a = 2.51;
    let b = 0.03;
    let c = 2.43;
    let d = 0.59;
    let e = 0.14;
    return clamp((x * (a * x + b)) / (x * (c * x + d) + e), vec3<f32>(0.0), vec3<f32>(1.0));
}

// Colors a screen has stay as they are; brighter ones come near white.
fn neutral(x: vec3<f32>) -> vec3<f32> {
    let start = 0.8;
    let most = max(x.r, max(x.g, x.b));
    if (most < start) { return x; }
    let room = 1.0 - start;
    let fit = 1.0 - room * room / (most + room - start);
    let white = 1.0 - 1.0 / (0.15 * (most - fit) + 1.0);
    return mix(x * fit / most, vec3<f32>(fit), white);
}

fn linear_to_srgb(x: vec3<f32>) -> vec3<f32> {
    let low = x * 12.92;
    let high = 1.055 * pow(x, vec3<f32>(1.0 / 2.4)) - 0.055;
    return select(high, low, x <= vec3<f32>(0.0031308));
}

@fragment
fn composite(in: VertexOutput) -> @location(0) vec4<f32> {
    let sampled = textureSampleLevel(source, linear_sampler, in.uv, 0.0);
    var color = sampled.rgb * params.b.x;
    if (params.e.w > 0.5) {
        color += textureSampleLevel(bloom, linear_sampler, in.uv, 0.0).rgb * params.b.y;
    }
    let mode = params.b.z;
    if (mode > 2.5) {
        color = neutral(color);
    } else if (mode > 1.5) {
        color = aces(color);
    } else if (mode > 0.5) {
        color = color / (vec3<f32>(1.0) + color);
    }
    // Grade in display-referred linear space: lift, gain/tint, contrast, saturation.
    color = params.e.rgb + color * params.d.rgb;
    color = (color - vec3<f32>(0.18)) * params.c.y + vec3<f32>(0.18);
    let luma = dot(color, vec3<f32>(0.2126, 0.7152, 0.0722));
    color = mix(vec3<f32>(luma), color, params.c.x);
    // Vignette: darken towards the corners.
    let centered = (in.uv - vec2<f32>(0.5)) * 2.0;
    let distance = length(centered) / 1.41421356;
    let falloff = smoothstep(params.c.w, params.c.w + max(params.d.w, 1e-4), distance);
    color *= 1.0 - params.c.z * falloff;
    color = clamp(color, vec3<f32>(0.0), vec3<f32>(1.0));
    if (params.b.w > 0.5) {
        color = linear_to_srgb(color);
    }
    return vec4<f32>(color, 1.0);
}

// Edge smoothing after Lottes' FXAA: finds the edge between two pixels that
// differ, follows it both ways to its ends, and mixes in as much of the other
// side as the edge covers of this pixel.

fn picture(at: vec2<i32>) -> vec3<f32> {
    let last = vec2<i32>(textureDimensions(source)) - 1;
    return textureLoad(source, clamp(at, vec2<i32>(0), last), 0).rgb;
}

// How bright it looks.
fn seen(c: vec3<f32>) -> f32 {
    let l = dot(c, vec3<f32>(0.299, 0.587, 0.114));
    return select(l, sqrt(l), params.a.x > 0.5);
}

fn seen_at(at: vec2<i32>) -> f32 {
    return seen(picture(at));
}

fn srgb_to_linear(x: vec3<f32>) -> vec3<f32> {
    let high = pow((x + 0.055) / 1.055, vec3<f32>(2.4));
    return select(high, x / 12.92, x <= vec3<f32>(0.04045));
}

@fragment
fn smooth_edges(in: VertexOutput) -> @location(0) vec4<f32> {
    let at = vec2<i32>(in.position.xy);
    let here = picture(at);
    let m = seen(here);
    let n = seen_at(at + vec2<i32>(0, -1));
    let s = seen_at(at + vec2<i32>(0, 1));
    let w = seen_at(at + vec2<i32>(-1, 0));
    let e = seen_at(at + vec2<i32>(1, 0));
    let most = max(m, max(max(n, s), max(w, e)));
    let range = most - min(m, min(min(n, s), min(w, e)));
    if (range < max(0.0312, most * 0.125)) {
        return vec4<f32>(here, 1.0);
    }
    let nw = seen_at(at + vec2<i32>(-1, -1));
    let ne = seen_at(at + vec2<i32>(1, -1));
    let sw = seen_at(at + vec2<i32>(-1, 1));
    let se = seen_at(at + vec2<i32>(1, 1));
    let up_down = abs(nw + sw - 2.0 * w) + 2.0 * abs(n + s - 2.0 * m) + abs(ne + se - 2.0 * e);
    let sideways = abs(nw + ne - 2.0 * n) + 2.0 * abs(w + e - 2.0 * m) + abs(sw + se - 2.0 * s);
    let flat_edge = up_down >= sideways;
    let along = select(vec2<i32>(0, 1), vec2<i32>(1, 0), flat_edge);
    let before = select(w, n, flat_edge);
    let after = select(e, s, flat_edge);
    var across = vec2<i32>(1, 1) - along;
    var other = after;
    if (abs(before - m) >= abs(after - m)) {
        across = -across;
        other = before;
    }
    // Follow the edge: its two sides together stay as bright as here.
    let middle = (m + other) * 0.5;
    let enough = abs(other - m) * 0.25;
    var ends = vec2<f32>(0.0);
    var found = vec2<f32>(0.0);
    for (var side = 0; side < 2; side++) {
        let step = along * (side * 2 - 1);
        for (var i = 1; i <= 24; i++) {
            let p = at + step * i;
            let off = (seen_at(p) + seen_at(p + across)) * 0.5 - middle;
            ends[side] = f32(i);
            if (abs(off) >= enough) {
                found[side] = off;
                break;
            }
        }
    }
    let near = select(1, 0, ends.x < ends.y);
    // This side of the edge gives way only where it ends on the other's.
    var part = 0.0;
    if ((found[near] < 0.0) != (m < middle)) {
        part = 0.5 - (ends[near] - 0.5) / max(ends.x + ends.y - 1.0, 1.0);
    }
    // Single pixels and thin lines.
    let around = (2.0 * (n + s + w + e) + nw + ne + sw + se) / 12.0;
    let lone = smoothstep(0.0, 1.0, clamp(abs(around - m) / range, 0.0, 1.0));
    part = clamp(max(part, lone * lone * 0.5), 0.0, 0.5);
    let there = picture(at + across);
    if (params.a.x > 0.5) {
        return vec4<f32>(mix(here, there, part), 1.0);
    }
    let light = mix(srgb_to_linear(here), srgb_to_linear(there), part);
    return vec4<f32>(linear_to_srgb(light), 1.0);
}
