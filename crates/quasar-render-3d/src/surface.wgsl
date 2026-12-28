// What a shader of a material works with (`MaterialShader`): it is given an
// input, and changes what is in an output.

// One place of a surface, before light shines on it.
struct Surface {
    // Of the light it gets back, or mirrored by metal. Next: 1 is solid.
    color: vec3<f32>, opacity: f32,
    // In the world, bumps included. Next: 1 is bare metal.
    normal: vec3<f32>, metal: f32,
    // Light of its own. Next: 0 is a mirror and 1 chalk.
    glow: vec3<f32>, roughness: f32,
    // How much it mirrors from straight ahead, and how much light from around
    // gets there.
    reflectance: f32, openness: f32,
    // How much light goes through, and how far.
    transmission: f32, thickness: f32,
}
struct SurfaceInput {
    uv: vec2<f32>,
    // On the screen.
    pixel: vec2<f32>,
    // In the world, and before the thing was placed in it.
    position: vec3<f32>, own_position: vec3<f32>,
    // Without bumps, toward the side that is seen.
    normal: vec3<f32>,
    toward_eye: vec3<f32>,
    // Of the vertices.
    color: vec4<f32>,
    // Whether the front of a triangle is seen.
    front: bool,
    // In seconds.
    time: f32,
}
// A vertex, before the thing is placed in the world.
struct Shape {
    position: vec3<f32>,
    normal: vec3<f32>,
    uv: vec2<f32>,
}
struct ShapeInput {
    // Where it is in the world.
    place: mat4x4<f32>,
    color: vec4<f32>,
    time: f32,
}
