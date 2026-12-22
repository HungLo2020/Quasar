// Plants, after `lighting.wgsl` (group 0). Each instance is one of them.
struct Kind {
    // Color; how much wind moves it.
    color: vec4<f32>,
    // How much there is, and of the ground below it. How far it is seen, and
    // the part that is drawn.
    there: vec4<f32>,
}
struct Frame {
    view_projection: mat4x4<f32>,
    // Where the terrain is; seconds.
    place: vec4<f32>,
    // Where it is seen from, in the terrain.
    eye: vec4<f32>,
    // Where the wind blows to, and how fast.
    wind: vec4<f32>,
    kinds: array<Kind, 64>,
}
@group(1) @binding(0) var<uniform> frame: Frame;
@group(1) @binding(1) var pictures: texture_2d_array<f32>;
@group(1) @binding(2) var repeating: sampler;

struct In {
    @location(0) at: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) color: vec4<f32>,
    @location(3) uv_sway: vec3<f32>,
    @location(4) look: u32,
    @location(5) place: vec4<f32>,
    @location(6) turn: vec4<f32>,
    // How much there has to be for it to be there, or -1; its own number.
    @location(7) from_own: vec2<f32>,
}
struct Out {
    @builtin(position) clip: vec4<f32>,
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) color: vec4<f32>,
    @location(3) uv: vec2<f32>,
    @location(4) @interpolate(flat) look: u32,
}

// The same as `patchy` in quasar-terrain.
fn wave(x: f32, z: f32) -> f32 { return (sin(x) + sin(z)) * 0.25 + 0.5; }
fn patchy(amount: f32, x: f32, z: f32) -> f32 {
    if amount >= 1.0 { return 1.0; }
    let noise = wave(x * 0.071 + z * 0.043, z * 0.083 - x * 0.037) * 0.6
        + wave(x * 0.31 - z * 0.17, z * 0.29 + x * 0.21) * 0.4;
    return clamp((amount * 1.4 - noise) / 0.4, 0.0, 1.0);
}

fn turned(q: vec4<f32>, v: vec3<f32>) -> vec3<f32> {
    return v + 2.0 * cross(q.xyz, cross(q.xyz, v) + q.w * v);
}

// How large it is, as `Plant::grown` says, and less where it is far away.
fn grown(in: In, kind: Kind) -> f32 {
    let own = in.from_own.y;
    if kind.there.w < own { return 0.0; }
    var size = in.place.w;
    if in.from_own.x >= 0.0 {
        let amount = kind.there.x * patchy(kind.there.y, in.place.x, in.place.z);
        let t = clamp((amount * 1.15 - in.from_own.x) / 0.15, 0.0, 1.0);
        size *= t * t * (3.0 - 2.0 * t);
    }
    let away = distance(in.place.xyz, frame.eye.xyz) / kind.there.z;
    return size * clamp((0.85 + 0.15 * own - away) / 0.12, 0.0, 1.0);
}

@vertex fn vs(in: In) -> Out {
    var out: Out;
    let kind = frame.kinds[in.look & 0xffu];
    let size = grown(in, kind);
    if size <= 0.0 {
        out.clip = vec4<f32>(0.0, 0.0, 2.0, 1.0);
        return out;
    }
    let turn = normalize(in.turn);
    var at = in.place.xyz + turned(turn, in.at * size);
    let speed = length(frame.wind.xy) * kind.color.a;
    if speed > 0.0 && in.uv_sway.z > 0.0 {
        // Gusts run over the land, and each plant trembles by itself.
        let dir = frame.wind.xy / max(length(frame.wind.xy), 1e-3);
        let along = dot(in.place.xz, dir);
        let across = dot(in.place.xz, vec2<f32>(-dir.y, dir.x));
        let time = frame.place.w;
        let gust = sin(along * 0.11 - time * 1.7 + sin(across * 0.07 + time * 0.3)) * 0.35 + 0.5;
        let tremble = sin(time * (4.0 + 2.0 * in.from_own.y) + in.from_own.y * 40.0) * 0.18;
        let far = speed / (1.0 + speed * 0.07) * 0.045 * in.uv_sway.z * size;
        let push = dir * far * (gust + tremble);
        at += vec3<f32>(push.x, -length(push) * 0.35, push.y);
    }
    out.position = at + frame.place.xyz;
    out.clip = frame.view_projection * vec4<f32>(out.position, 1.0);
    out.normal = turned(turn, in.normal);
    // No two are of quite the same color.
    let own = in.from_own.y;
    // With a picture, the color of the shape only tints it.
    var own_color = in.color.rgb;
    if in.look < 0x10000u { own_color = chosen_color(own_color); }
    var color = own_color * chosen_color(kind.color.rgb);
    if (in.look & 0x100u) != 0u {
        let which = i32(own * 97.0) % 5;
        color = own_color * chosen_color(array<vec3<f32>, 5>(
            vec3<f32>(0.85, 0.85, 0.8), vec3<f32>(0.85, 0.55, 0.04), vec3<f32>(0.7, 0.05, 0.06),
            vec3<f32>(0.3, 0.12, 0.65), vec3<f32>(0.8, 0.25, 0.45))[which]);
    } else if in.look < 0x10000u {
        let warm = fract(own * 13.7);
        color *= mix(vec3<f32>(0.78, 0.85, 0.8), vec3<f32>(1.3, 1.12, 0.9), warm);
    }
    out.color = vec4<f32>(color, in.color.a);
    out.uv = in.uv_sway.xy;
    out.look = in.look;
    return out;
}

fn picture(in: Out) -> vec4<f32> {
    // Asked for always, as it needs the pixels next to it.
    let layer = i32(in.look >> 16u);
    let seen = textureSample(pictures, repeating, in.uv, max(layer - 1, 0));
    return select(vec4<f32>(1.0), seen, layer > 0) * in.color;
}

@fragment fn fs_depth(in: Out) {
    if picture(in).a < 0.5 { discard; }
}

@fragment fn fs(in: Out, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    let color = picture(in);
    if color.a < 0.5 { discard; }
    var normal = normalize(in.normal);
    if !front && (in.look & 0x200u) != 0u { normal = -normal; }
    let lit = lit_color(color.rgb, normal, normal, in.position, 1.0, vec4<f32>(0.0), true);
    let color_out = apply_fog(lit, in.position);
    return vec4<f32>(color_out, solid_alpha());
}
