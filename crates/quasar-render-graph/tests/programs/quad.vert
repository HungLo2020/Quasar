#version 450
// Two triangles over the first half of the rows, where Vulkan's clip space
// starts at -1.
layout(location = 0) out vec2 uv;
void main() {
    vec2 corners[6] = vec2[](vec2(0, 0), vec2(1, 0), vec2(0, 1), vec2(0, 1), vec2(1, 0), vec2(1, 1));
    uv = corners[gl_VertexIndex];
    gl_Position = vec4(uv.x * 2.0 - 1.0, uv.y - 1.0, 0.0, 1.0);
}
