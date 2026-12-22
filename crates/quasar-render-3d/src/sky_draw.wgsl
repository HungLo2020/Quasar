// The sky behind everything, after `sky.wgsl`.
struct View { from_clip: mat4x4<f32>, eye: vec4<f32> }
@group(0) @binding(1) var<uniform> view: View;
@group(0) @binding(2) var picture: texture_2d<f32>;
@group(0) @binding(3) var around: sampler;

struct Out { @builtin(position) clip: vec4<f32>, @location(0) screen: vec2<f32> }

@vertex fn vs(@builtin(vertex_index) i: u32) -> Out {
    let p = vec2<f32>(f32(i32(i & 1u) * 4 - 1), f32(i32(i >> 1u) * 4 - 1));
    return Out(vec4<f32>(p, 1.0, 1.0), p);
}

@fragment fn fs(in: Out) -> @location(0) vec4<f32> {
    // Two points along the way it is seen; the far one may be endless.
    let near = view.from_clip * vec4<f32>(in.screen, 0.0, 1.0);
    let far = view.from_clip * vec4<f32>(in.screen, 0.9, 1.0);
    let dir = normalize(far.xyz / far.w - near.xyz / near.w);
    var color: vec3<f32>;
    if sky_has_picture() {
        let across = atan2(dir.z, dir.x) / 6.2831853 + 0.5 + sky.drifted.z / 6.2831853;
        let down = acos(clamp(dir.y, -1.0, 1.0)) / 3.14159265;
        color = sky_decoded(textureSampleLevel(picture, around, vec2<f32>(across, down), 0.0).rgb) * sky.drifted.w;
        color = mix(color, sky_decoded(sky.haze.rgb), sky.haze.w);
    } else {
        color = sky_air(dir);
        if sky.top.w > 0.003 && dir.y > -0.05 {
            color += sky_stars(dir) * smoothstep(-0.02, 0.2, dir.y);
        }
        color = sky_bodies(dir, color);
        color = sky_clouds(dir, color, 5);
        color = sky_decoded(sky_covered(color, dir));
    }
    // Hides the steps between the few dark colors of a night.
    let noise = (sky_hash2(in.clip.xy) - 0.5) / 400.0;
    color += select(noise, noise * 0.1, sky.light.w > 1.5);
    return vec4<f32>(max(color, vec3<f32>(0.0)), 1.0);
}
