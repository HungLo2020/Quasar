// Rain, snow and dust: small pictures in a box around the camera that has no
// end, since what leaves it on one side comes in on the other.
struct Falling {
    view_projection: mat4x4<f32>,
    roof: mat4x4<f32>,
    eye: vec4<f32>,     // w: size of the box
    moved: vec4<f32>,   // how far all have fallen, within the box; w: kind
    velocity: vec4<f32>, // w: time
    color: vec4<f32>,
    right: vec4<f32>,   // w: 1 if there is a roof map
    up: vec4<f32>,      // w: how many are drops and not splashes
    shape: vec4<f32>,   // half width, seconds it is long, sway
}
@group(0) @binding(0) var<uniform> f: Falling;
@group(0) @binding(1) var roof: texture_depth_2d;

struct Out {
    @builtin(position) clip: vec4<f32>,
    @location(0) at: vec2<f32>,
    @location(1) strength: f32,
    @location(2) @interpolate(flat) splash: f32,
}

// The closest speed to `speed` that comes round when the time starts over.
fn sway(speed: f32) -> f32 {
    let once = 6.2831853 / 600.0;
    return round(speed / once) * once;
}

fn hash(n: u32) -> vec4<f32> {
    var v = vec4<u32>(n, n ^ 0x9e3779b9u, n * 3u + 1u, n * 7u + 5u) * 1664525u + 1013904223u;
    v.x += v.y * v.w; v.y += v.z * v.x; v.z += v.x * v.y; v.w += v.y * v.z;
    v ^= v >> vec4<u32>(16u);
    v.x += v.y * v.w; v.y += v.z * v.x; v.z += v.x * v.y; v.w += v.y * v.z;
    return vec4<f32>(v >> vec4<u32>(8u)) / 16777216.0;
}

// The height of what is highest at `p`, as depth in the roof map: 1 is
// nothing.
fn roof_at(clip: vec3<f32>) -> f32 {
    let size = vec2<f32>(textureDimensions(roof));
    let uv = vec2<f32>(clip.x * 0.5 + 0.5, 0.5 - clip.y * 0.5);
    if any(uv <= vec2<f32>(0.0)) || any(uv >= vec2<f32>(1.0)) { return 1.0; }
    return textureLoad(roof, vec2<i32>(uv * size), 0);
}

@vertex fn vs(@builtin(vertex_index) v: u32, @builtin(instance_index) i: u32) -> Out {
    var out: Out;
    out.clip = vec4<f32>(0.0, 0.0, -2.0, 1.0);
    let corner = vec2<f32>(f32((v & 1u) * 2u) - 1.0, f32((v >> 1u) * 2u) - 1.0);
    let h = hash(i);
    let box = f.eye.w;
    let splash = f32(i) >= f.up.w;
    out.splash = f32(splash);
    var moved = f.moved.xyz;
    var life = 0.0;
    if splash {
        // Each lasts a moment and is elsewhere after that.
        let t = f.velocity.w * 3.0 + h.w;
        life = fract(t);
        let again = hash(i * 31u + u32(floor(t)) % 4096u);
        moved = vec3<f32>(again.x, 0.0, again.y) * box;
    }
    var p = (fract((h.xyz * box + moved - f.eye.xyz) / box) - 0.5) * box;
    if f.shape.z > 0.0 {
        let t = f.velocity.w + h.w * 6.28;
        p += vec3<f32>(sin(t * sway(1.0 + h.x)), 0.4 * sin(t * sway(1.3)), cos(t * sway(1.0 + h.z))) * f.shape.z;
    }
    let away = length(p.xz) / (box * 0.5);
    out.strength = f.color.a * (1.0 - smoothstep(0.6, 1.0, away));
    p += f.eye.xyz;
    if f.right.w > 0.5 {
        let seen = f.roof * vec4<f32>(p, 1.0);
        let under = roof_at(seen.xyz);
        if splash {
            if under >= 1.0 { return out; }
            // Down to what it falls on.
            let deep = f.roof * vec4<f32>(p.x, p.y - 1.0, p.z, 1.0);
            p.y -= (under - seen.z) / (deep.z - seen.z) - 0.02;
        } else if seen.z > under { return out; }
    } else if splash { return out; }
    var offset: vec3<f32>;
    if splash {
        let size = (0.03 + 0.09 * life) * (0.7 + h.y);
        offset = vec3<f32>(corner.x, 0.0, corner.y) * size;
        out.strength *= (1.0 - life) * 0.9;
        if length(p - f.eye.xyz) > box * 0.5 { return out; }
    } else if f.shape.y > 0.0 {
        let along = f.velocity.xyz * f.shape.y * (0.7 + 0.6 * h.w);
        let side = normalize(cross(f.velocity.xyz, p - f.eye.xyz));
        offset = side * corner.x * f.shape.x + along * corner.y * 0.5;
    } else {
        offset = (f.right.xyz * corner.x + f.up.xyz * corner.y) * f.shape.x * (0.6 + 0.8 * h.w);
    }
    // Not into the eye.
    out.strength *= smoothstep(0.3, 1.5, length(p - f.eye.xyz));
    out.at = corner;
    out.clip = f.view_projection * vec4<f32>(p + offset, 1.0);
    return out;
}

@fragment fn fs(in: Out) -> @location(0) vec4<f32> {
    let r = length(in.at);
    var alpha: f32;
    if in.splash > 0.5 {
        alpha = smoothstep(1.0, 0.8, r) * smoothstep(0.45, 0.8, r);
    } else if f.moved.w < 0.5 {
        alpha = (1.0 - abs(in.at.x)) * (1.0 - in.at.y * in.at.y);
    } else {
        alpha = smoothstep(1.0, select(0.4, 0.0, f.moved.w > 1.5), r);
    }
    return vec4<f32>(f.color.rgb, alpha * in.strength);
}
