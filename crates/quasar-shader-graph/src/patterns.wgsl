// What nodes need besides WGSL's own functions. Each part is added to a shader
// that uses it. The numbers are made from whole ones, so they are the same on
// every graphics card.

//! hash
fn graph_hash(at: vec3<i32>) -> vec3<f32> {
    var v = bitcast<vec3<u32>>(at) * 1664525u + 1013904223u;
    v.x += v.y * v.z;
    v.y += v.z * v.x;
    v.z += v.x * v.y;
    v ^= v >> vec3<u32>(16u);
    v.x += v.y * v.z;
    v.y += v.z * v.x;
    v.z += v.x * v.y;
    return vec3<f32>(v >> vec3<u32>(8u)) / 16777216.0;
}
//! noise
fn graph_noise(at: vec3<f32>) -> f32 {
    let low = floor(at);
    let part = at - low;
    let share = part * part * part * (part * (part * 6.0 - 15.0) + 10.0);
    let c = vec3<i32>(low);
    let front = mix(
        mix(graph_hash(c).x, graph_hash(c + vec3<i32>(1, 0, 0)).x, share.x),
        mix(graph_hash(c + vec3<i32>(0, 1, 0)).x, graph_hash(c + vec3<i32>(1, 1, 0)).x, share.x),
        share.y,
    );
    let back = mix(
        mix(graph_hash(c + vec3<i32>(0, 0, 1)).x, graph_hash(c + vec3<i32>(1, 0, 1)).x, share.x),
        mix(graph_hash(c + vec3<i32>(0, 1, 1)).x, graph_hash(c + vec3<i32>(1, 1, 1)).x, share.x),
        share.y,
    );
    return mix(front, back, share.z);
}
//! layered_noise
fn graph_layered_noise(at: vec3<f32>) -> f32 {
    var sum = 0.0;
    var p = at;
    var weight = 8.0 / 15.0;
    for (var i = 0; i < 4; i++) {
        sum += graph_noise(p) * weight;
        p = p * 2.0 + 17.3;
        weight *= 0.5;
    }
    return sum;
}
//! cells
fn graph_cells(at: vec3<f32>) -> vec2<f32> {
    let low = floor(at);
    let c = vec3<i32>(low);
    var near = vec2<f32>(8.0, 0.0);
    for (var x = -1; x <= 1; x++) {
        for (var y = -1; y <= 1; y++) {
            for (var z = -1; z <= 1; z++) {
                let step = vec3<i32>(x, y, z);
                let point = graph_hash(c + step);
                let way = low + vec3<f32>(step) + point - at;
                let far = dot(way, way);
                if far < near.x {
                    near = vec2<f32>(far, fract(point.x * 7.0 + point.y * 13.0));
                }
            }
        }
    }
    return vec2<f32>(sqrt(near.x), near.y);
}
//! checker
fn graph_checker(at: vec2<f32>) -> f32 {
    let c = floor(at);
    let sum = c.x + c.y;
    return sum - 2.0 * floor(sum * 0.5);
}
//! turn
fn graph_turn(at: vec2<f32>, around: vec2<f32>, turns: f32) -> vec2<f32> {
    let angle = turns * 6.2831853;
    let p = at - around;
    let c = cos(angle);
    let s = sin(angle);
    return around + vec2<f32>(p.x * c - p.y * s, p.x * s + p.y * c);
}
//! bumps
fn graph_bumps(height: f32, position: vec3<f32>, normal: vec3<f32>) -> vec3<f32> {
    let along_x = dpdx(position);
    let along_y = dpdy(position);
    let a = cross(along_y, normal);
    let b = cross(normal, along_x);
    let size = dot(along_x, a);
    let slope = sign(size) * (dpdx(height) * a + dpdy(height) * b);
    return normalize(max(abs(size), 1e-12) * normal - slope);
}
