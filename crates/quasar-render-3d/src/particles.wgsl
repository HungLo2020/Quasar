// GPU particles: a compute step moves every slot, and one instanced draw
// shows live slots as quads that face the camera (6 vertices each). The rules
// are those of `Particle::step` and `ParticleEffect` in `quasar-particles`.
struct Particle {
    // xyz place, w age in seconds
    at: vec4<f32>,
    // xyz velocity, w seconds it lives (0: empty slot)
    velocity: vec4<f32>,
    // x angle, y spin a second, z scale
    turn: vec4<f32>,
};

// --- simulate ---
struct Step {
    // xyz pull, w seconds of one step
    pull: vec4<f32>,
    // xyz by how much all numbers got smaller, w how many steps
    shift: vec4<f32>,
    // x drag, y sway, z 1 when flat, w slots in use
    rules: vec4<f32>,
};

@group(0) @binding(0) var<storage, read_write> particles: array<Particle>;
@group(0) @binding(1) var<uniform> sim: Step;

@compute @workgroup_size(64)
fn simulate(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= u32(sim.rules.w)) {
        return;
    }
    let p = particles[id.x];
    let life = p.velocity.w;
    if (p.at.w >= life) {
        return;
    }
    let dt = sim.pull.w;
    let slower = exp(-sim.rules.x * dt);
    let own = life * 97.0 + p.turn.z * 31.0;
    var at = p.at.xyz - sim.shift.xyz;
    var velocity = p.velocity.xyz;
    var angle = p.turn.x;
    var age = p.at.w;
    for (var i = 0u; i < u32(sim.shift.w); i++) {
        velocity = (velocity + sim.pull.xyz * dt) * slower;
        at += velocity * dt;
        if (sim.rules.y != 0.0) {
            let t = age * 2.5 + own;
            let sway = vec3<f32>(sin(t), 0.0, cos(t * 0.8 + 1.7) * (1.0 - sim.rules.z));
            at += sway * sim.rules.y * dt;
        }
        angle += p.turn.y * dt;
        age += dt;
    }
    particles[id.x] = Particle(
        vec4<f32>(at, age),
        vec4<f32>(velocity, life),
        vec4<f32>(angle, p.turn.yzw),
    );
}

// --- draw ---
struct View {
    view_projection: mat4x4<f32>,
    inverse_view_projection: mat4x4<f32>,
    // The space that places are measured in.
    space: mat4x4<f32>,
    // w: how much larger that space makes things
    right: vec4<f32>,
    // w: 1 when there is a picture
    up: vec4<f32>,
    // xyz toward what the camera sees, w: seconds of their way they cover
    forward: vec4<f32>,
    // x soft fade distance (0 = hard), yz target size in pixels
    soft: vec4<f32>,
    // xy size at first and at the end, z how many colors, w 1 to decode them
    look: vec4<f32>,
    colors: array<vec4<f32>, 16>,
};

@group(0) @binding(0) var<storage, read> live: array<Particle>;
@group(0) @binding(2) var<uniform> view: View;
@group(0) @binding(3) var sprite: texture_2d<f32>;
@group(0) @binding(4) var sprite_sampler: sampler;
@group(0) @binding(5) var scene_depth: texture_depth_2d;

fn world_from(pixel: vec2<f32>, depth: f32) -> vec3<f32> {
    let uv = pixel / view.soft.yz;
    let world = view.inverse_view_projection * vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, depth, 1.0);
    return world.xyz / world.w;
}

fn decoded(c: vec3<f32>) -> vec3<f32> {
    if (view.look.w < 0.5) {
        return c;
    }
    // As `chosen_light` does: brighter than white stays so.
    let most = max(1.0, max(c.r, max(c.g, c.b)));
    let n = c / most;
    return select(pow((n + 0.055) / 1.055, vec3<f32>(2.4)), n / 12.92, n <= vec3<f32>(0.04045)) * most;
}

fn color_after(part: f32) -> vec4<f32> {
    let last = view.look.z - 1.0;
    let at = part * last;
    let i = min(floor(at), max(last - 1.0, 0.0));
    let color = mix(view.colors[u32(i)], view.colors[u32(min(i + 1.0, last))], at - i);
    return max(color, vec4<f32>(0.0));
}

struct VertexOutput {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vertex: u32, @builtin(instance_index) instance: u32) -> VertexOutput {
    var out: VertexOutput;
    let p = live[instance];
    let life = p.velocity.w;
    if (p.at.w >= life) {
        out.clip = vec4<f32>(2.0, 2.0, 2.0, 1.0); // outside the clip volume
        return out;
    }
    let part = clamp(p.at.w / life, 0.0, 1.0);
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(-0.5, -0.5), vec2<f32>(0.5, -0.5), vec2<f32>(0.5, 0.5),
        vec2<f32>(-0.5, -0.5), vec2<f32>(0.5, 0.5), vec2<f32>(-0.5, 0.5),
    );
    let corner = corners[vertex];
    let size = mix(view.look.x, view.look.y, part) * p.turn.z * view.right.w;
    var right = (view.right.xyz * cos(p.turn.x) + view.up.xyz * sin(p.turn.x)) * size;
    var up = (view.up.xyz * cos(p.turn.x) - view.right.xyz * sin(p.turn.x)) * size;
    // Along its way as it is seen, when it is stretched.
    let velocity = (view.space * vec4<f32>(p.velocity.xyz, 0.0)).xyz;
    let seen = velocity - view.forward.xyz * dot(velocity, view.forward.xyz);
    let fast = length(seen);
    if (view.forward.w > 0.0 && fast > 1e-6) {
        let way = seen / fast;
        right = cross(way, view.forward.xyz) * size;
        up = way * (size + fast * view.forward.w);
    }
    let world = (view.space * vec4<f32>(p.at.xyz, 1.0)).xyz + right * corner.x + up * corner.y;
    out.clip = view.view_projection * vec4<f32>(world, 1.0);
    out.uv = vec2<f32>(corner.x + 0.5, 0.5 - corner.y);
    let color = color_after(part);
    out.color = vec4<f32>(decoded(color.rgb), color.a);
    return out;
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    var color = in.color;
    if (view.up.w > 0.5) {
        let picture = textureSample(sprite, sprite_sampler, in.uv);
        color *= vec4<f32>(decoded(picture.rgb), picture.a);
    } else {
        // A soft round dot.
        let near = clamp(1.0 - length(in.uv * 2.0 - 1.0), 0.0, 1.0);
        color.a *= near * near * (3.0 - 2.0 * near);
    }
    if (view.soft.x > 0.0) {
        // Fade where the quad nears the geometry behind it.
        let scene = textureLoad(scene_depth, vec2<i32>(in.clip.xy), 0);
        let gap = distance(world_from(in.clip.xy, scene), world_from(in.clip.xy, in.clip.z));
        color.a *= clamp(gap / view.soft.x, 0.0, 1.0);
    }
    if (color.a <= 0.002) {
        discard;
    }
    return color;
}
