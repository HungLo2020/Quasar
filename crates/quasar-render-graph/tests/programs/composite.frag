#version 450
// What a GLSL shader pack's composite pass looks like: combined samplers by
// number, a helper that takes one, and std140 blocks.
layout(set = 0, binding = 0) uniform Transforms { mat4 texture_matrix; } transforms;
layout(set = 0, binding = 1) uniform Scalars { float gain; vec3 fog; float extra; } scalars;
layout(set = 1, binding = 3) uniform sampler2D colortex0;
layout(set = 1, binding = 4) uniform sampler2D colortex1;
layout(set = 1, binding = 5) uniform sampler2D depthtex;
layout(set = 1, binding = 6) uniform sampler2DShadow shadowtex;
layout(set = 1, binding = 7) uniform sampler2D unused;
layout(location = 0) in vec2 uv;
layout(location = 0) out vec4 color;

vec4 twice(sampler2D map, vec2 at) { return texture(map, at) + texture(map, at); }

void main() {
    vec2 at = (transforms.texture_matrix * vec4(uv, 0.0, 1.0)).xy;
    ivec2 texel = ivec2(at * vec2(textureSize(depthtex, 0)));
    color = vec4(
        twice(colortex0, at).r * scalars.gain,
        textureLod(colortex1, at, 9.0).g + scalars.fog.y,
        texelFetch(depthtex, texel, 0).r * texture(depthtex, at).r,
        texture(shadowtex, vec3(at, 0.5)));
}
