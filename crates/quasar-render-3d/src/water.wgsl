// Seas, lakes and rivers, after `lighting.wgsl` (group 0) and `sky.wgsl`.
struct Water {
    view_projection: mat4x4<f32>,
    from_clip: mat4x4<f32>,
    // Added to every point; w: 1 for a river.
    origin: vec4<f32>,
    // Middle and half the size of a lake (0 has no end).
    lake: vec4<f32>,
    // rgb; w: how far one sees into it.
    color: vec4<f32>,
    // rgb; w: foam.
    deep: vec4<f32>,
    // Way of still water, its speed, seconds.
    flow: vec4<f32>,
    // 1 if there is a picture of what is behind, 1 if its depth is known, 1
    // if the eye is under water.
    has: vec4<f32>,
    // Along X, along Z, height, how far it has gone.
    waves: array<vec4<f32>, 4>,
}
@group(1) @binding(0) var<uniform> water: Water;
@group(1) @binding(1) var<uniform> sky: Sky;
@group(1) @binding(2) var behind: texture_2d<f32>;
@group(1) @binding(3) var behind_depth: texture_depth_2d;
@group(1) @binding(4) var smoothly: sampler;

struct Out {
    @builtin(position) clip: vec4<f32>,
    @location(0) position: vec3<f32>,
    // The way it flows, how steep it is, across from -1 to 1.
    @location(1) way: vec4<f32>,
    // How high the wave is there, next to the highest.
    @location(2) crest: f32,
}

// Height, slope along X and along Z: the same as `WaterSurface::wave`.
fn wave(p: vec2<f32>) -> vec3<f32> {
    var out = vec3<f32>(0.0);
    for (var i = 0; i < 4; i++) {
        let w = water.waves[i];
        let angle = dot(w.xy, p) - w.w;
        let crest = 2.0 * exp(sin(angle) - 1.0);
        out += w.z * vec3<f32>(crest - 0.9316, crest * cos(angle) * w.xy);
    }
    return out;
}

@vertex fn vs(@location(0) point: vec4<f32>, @location(1) way: vec4<f32>) -> Out {
    var out: Out;
    var p = point.xyz + water.origin.xyz;
    let w = wave(p.xz);
    // Far away the points are too far apart for waves.
    let away = length(p.xz - lighting.eye.xz);
    let near = 1.0 - smoothstep(150.0, 600.0, away);
    p.y += w.x * near;
    out.position = p;
    out.clip = water.view_projection * vec4<f32>(p, 1.0);
    out.way = vec4<f32>(way.xyz, point.w);
    let most = water.waves[0].z + water.waves[1].z + water.waves[2].z + water.waves[3].z;
    out.crest = w.x / max(most, 1e-4) * near;
    return out;
}

// Which way value noise rises.
fn rise(p: vec2<f32>) -> vec2<f32> {
    let i = floor(p); let f = p - i;
    let u = f * f * (3.0 - 2.0 * f); let du = 6.0 * f * (1.0 - f);
    let a = sky_hash2(i); let b = sky_hash2(i + vec2<f32>(1.0, 0.0));
    let c = sky_hash2(i + vec2<f32>(0.0, 1.0)); let d = sky_hash2(i + vec2<f32>(1.0, 1.0));
    let k = a - b - c + d;
    return du * vec2<f32>(b - a + k * u.y, c - a + k * u.x);
}

fn ripples(p: vec2<f32>, t: f32) -> vec2<f32> {
    let turned = vec2<f32>(p.x * 0.8 - p.y * 0.6, p.x * 0.6 + p.y * 0.8);
    let a = rise(p * 1.1 + vec2<f32>(t * 0.55, t * 0.3));
    let b = rise(turned * 2.3 + vec2<f32>(-t * 0.7, t * 0.45) + 31.0);
    let c = rise(p * 5.1 + vec2<f32>(t * 0.9, -t * 1.1) + 77.0);
    return a * 0.05 + vec2<f32>(b.x * 0.8 + b.y * 0.6, b.y * 0.8 - b.x * 0.6) * 0.045 + c * 0.03;
}

fn place_of(uv: vec2<f32>, depth: f32) -> vec3<f32> {
    let p = water.from_clip * vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, depth, 1.0);
    return p.xyz / p.w;
}

fn depth_at(uv: vec2<f32>) -> f32 {
    let size = vec2<f32>(textureDimensions(behind_depth));
    return textureLoad(behind_depth, vec2<i32>(clamp(uv * size, vec2<f32>(0.0), size - 1.0)), 0);
}

// What the picture shows in the direction `dir` from `from`; a is how sure
// that is.
fn mirrored(start: vec3<f32>, dir: vec3<f32>, noise: f32) -> vec4<f32> {
    var far = 1.0 + noise * 0.8;
    var before = 0.0;
    for (var i = 0; i < 26; i++) {
        let p = start + dir * far;
        let c = water.view_projection * vec4<f32>(p, 1.0);
        if c.w <= 0.0 { break; }
        let uv = vec2<f32>(c.x / c.w * 0.5 + 0.5, 0.5 - c.y / c.w * 0.5);
        if any(uv < vec2<f32>(0.0)) || any(uv > vec2<f32>(1.0)) { break; }
        let seen = depth_at(uv);
        if seen < 1.0 && c.z / c.w > seen {
            // Behind it: near enough to be what it hits?
            let hit = place_of(uv, seen);
            let gap = length(p - lighting.eye.xyz) - length(hit - lighting.eye.xyz);
            if gap < (far - before) * 2.0 + 0.5 && hit.y > start.y - 0.2 {
                let edge = min(min(uv.x, 1.0 - uv.x), min(uv.y, 1.0 - uv.y));
                let color = textureSampleLevel(behind, smoothly, uv, 0.0).rgb;
                return vec4<f32>(color, smoothstep(0.0, 0.08, edge));
            }
        }
        before = far;
        far = far * 1.28 + 0.1;
    }
    return vec4<f32>(0.0);
}

@fragment fn fs(in: Out, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    let p = in.position;
    let river = water.origin.w > 0.5;
    if !river {
        let off = abs(p.xz - water.lake.xy);
        if (water.lake.z > 0.0 && off.x > water.lake.z) || (water.lake.w > 0.0 && off.y > water.lake.w) { discard; }
    }
    let uv = in.clip.xy / vec2<f32>(textureDimensions(behind_depth));
    let away = length(lighting.eye.xyz - p);
    let view = (lighting.eye.xyz - p) / max(away, 1e-4);
    let t = water.flow.w;

    // Ripples drift with the water. Two copies take turns, since one would
    // be pulled apart.
    let speed = water.flow.z * (1.0 - 0.6 * in.way.w * in.way.w * f32(river));
    let way = in.way.xy * speed;
    var small: vec2<f32>;
    if speed > 0.01 {
        let turn = fract(vec2<f32>(t * 0.5, t * 0.5 + 0.5));
        small = ripples(p.xz - way * turn.x * 2.0, t) * (1.0 - abs(turn.x * 2.0 - 1.0))
            + ripples(p.xz - way * turn.y * 2.0 + 13.7, t) * (1.0 - abs(turn.y * 2.0 - 1.0));
        small *= 1.0 + min(speed, 4.0) * 0.4;
    } else {
        small = ripples(p.xz, t);
    }
    small *= 1.0 / (1.0 + away * 0.012);
    let w = wave(p.xz);
    let slope = w.yz / (1.0 + away * 0.004) + small;
    var normal = normalize(vec3<f32>(-slope.x, 1.0, -slope.y));
    let under = water.has.z > 0.5;
    if under { normal = -normal; }

    // What is behind it, and how much water is between.
    var thick = 1e4;
    var ground = 1e4;
    var seen_uv = uv;
    if water.has.y > 0.5 {
        let d = depth_at(uv);
        if d < 1.0 {
            let q = place_of(uv, d);
            thick = length(q - p);
            ground = max(p.y - q.y, 0.0);
        }
        if water.has.x > 0.5 {
            let bend = normal.xz * (0.35 / (1.0 + away * 0.15)) * clamp(thick * 0.4, 0.0, 1.0);
            let bent = clamp(uv + bend, vec2<f32>(0.001), vec2<f32>(0.999));
            let e = depth_at(bent);
            // Not what is in front of the water.
            let q = place_of(bent, e);
            if e >= 1.0 || length(q - lighting.eye.xyz) > away {
                seen_uv = bent;
                if !under { thick = select(length(q - p), 1e4, e >= 1.0); }
            }
        }
    }

    let cosine = clamp(dot(view, normal), 0.0, 1.0);
    let lit_deep = lit_color(chosen_color(water.deep.rgb), normalize(vec3<f32>(normal.x * 0.5, 1.0, normal.z * 0.5)), vec3<f32>(0.0, 1.0, 0.0), p, 1.0, vec4<f32>(0.0), true);
    if under {
        // From below: a window to the sky above, and a mirror around it.
        let window = smoothstep(0.60, 0.72, cosine);
        var above = sky_decoded(sky_soft(normalize(-view + vec3<f32>(0.0, 0.3, 0.0) - normal * 0.2), 0));
        if water.has.x > 0.5 { above = textureSampleLevel(behind, smoothly, seen_uv, 0.0).rgb; }
        let color = mix(lit_deep * 1.6, above * chosen_color(water.color.rgb), 0.15 + 0.85 * window);
        return vec4<f32>(apply_fog(color, p), 1.0);
    }

    let fog = 1.0 - exp(-thick / max(water.color.w * 0.45, 1e-3));
    let tint = mix(vec3<f32>(1.0), chosen_color(water.color.rgb), 1.0 - exp(-thick / max(water.color.w * 0.2, 1e-3)));

    var mirror = 0.02 + 0.98 * pow(1.0 - cosine, 5.0);
    mirror = min(mirror, 0.75 + 0.25 * f32(away < 30.0)) * smoothstep(0.0, 0.05, thick);
    var dir = reflect(-view, normal);
    dir.y = abs(dir.y) + 0.01;
    dir = normalize(dir);
    var reflected = sky_decoded(sky_soft(dir, 3));
    if water.has.x > 0.5 && water.has.y > 0.5 && mirror > 0.04 {
        // Calmer than the sky's, or far away it would be only specks.
        let calm = normalize(vec3<f32>(-slope.x, 1.0 + away * 0.06, -slope.y));
        var to = reflect(-view, calm);
        to.y = abs(to.y) + 0.01;
        let real = mirrored(p, normalize(to), sky_hash2(in.clip.xy));
        reflected = mix(reflected, real.rgb, real.a);
    }

    // The sun on the ripples, and any other light.
    let shine = lit_color(vec3<f32>(0.0), normal, vec3<f32>(0.0, 1.0, 0.0), p, 2.0, vec4<f32>(vec3<f32>(1.6), 420.0), true);

    // Foam on shores, crests and rapids.
    var foam = 0.0;
    if water.deep.w > 0.0 {
        let at = p.xz - way * fract(t * 0.25) * 4.0;
        let spots = sky_noise(p.xz * 1.9 + small * 6.0 + t * 0.12) * 0.55 + sky_noise(at * 5.3 - t * 0.2) * 0.45;
        let shore = 1.0 - smoothstep(0.0, 0.45, ground);
        let beat = 0.5 + 0.5 * sin(ground * 9.0 + t * 1.3 + spots * 4.0);
        let crest = smoothstep(0.45, 1.0, in.crest) * smoothstep(0.12, 0.5, water.waves[0].z * 2.0);
        let rapid = smoothstep(0.08, 0.5, in.way.z);
        let much = max(max(shore * (0.55 + 0.45 * beat), crest * 0.7), rapid);
        foam = smoothstep(0.95 - much * 0.85, 1.25 - much * 0.85, spots + much * 0.25) * water.deep.w * 1.4;
        foam = clamp(foam, 0.0, 1.0) * smoothstep(0.0, 0.03, thick) * (1.0 - smoothstep(100.0, 400.0, away));
    }
    let white = lit_color(chosen_color(vec3<f32>(0.82, 0.87, 0.9)), vec3<f32>(0.0, 1.0, 0.0), vec3<f32>(0.0, 1.0, 0.0), p, 1.0, vec4<f32>(0.0), true);

    if water.has.x > 0.5 {
        let back = textureSampleLevel(behind, smoothly, seen_uv, 0.0).rgb;
        var color = mix(back * tint, lit_deep, fog);
        color = mix(color, reflected, mirror) + shine * smoothstep(0.0, 0.05, thick);
        color = mix(color, white, foam);
        return vec4<f32>(apply_fog(color, p), 1.0);
    }
    // Laid over what is there, which has its own fog.
    var solid = mix(max(fog, 1.0 - tint.r), 1.0, mirror);
    solid = max(solid, 0.0);
    var color = mix(lit_deep, reflected, mirror / max(solid, 1e-3)) + shine;
    color = mix(color, white, foam);
    solid = mix(solid, 1.0, foam);
    return vec4<f32>(apply_fog(color, p), solid);
}
