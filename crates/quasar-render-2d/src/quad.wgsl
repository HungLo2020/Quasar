// One instance per quad: origin and x axis, y axis, effect flags, the
// source rectangle in texels, or normalized with effects.x bit 22 (x, y,
// width, height), tint, clip (x0, y0, x1,
// y1) and four packed RGBA8 corner colours (top-left, top-right,
// bottom-left, bottom-right).
struct Quad { origin_x: vec4<f32>, axis_y: vec2<f32>, effects: vec2<u32>, source: vec4<f32>, color: vec4<f32>, clip: vec4<f32>, corners: vec4<u32> }
// size: canvas width and height in units, then units per target pixel.
// viewport: normalized target viewport. origin: viewport origin in pixels,
// then the extent clip positions divide by: the target's in pixels when the
// canvas maps one-to-one onto it, the canvas's in units when it has a
// projection and covers the target (order.y is 1), else zero. order.x: the quad's six corner numbers, two bits each, in
// drawing order (0 top-left, 1 top-right, 2 bottom-left, 3 bottom-right).
struct Frame { size: vec4<f32>, viewport: vec4<f32>, origin: vec4<f32>, order: vec4<u32> }
@group(0) @binding(0) var<storage,read> quads: array<Quad>;
@group(0) @binding(1) var<uniform> frame: Frame;
@group(1) @binding(0) var image: texture_2d<f32>;
@group(1) @binding(1) var image_sampler: sampler;
@group(1) @binding(2) var palette: texture_2d<f32>;
// Texel ties: a pixel centre this close below a texel edge takes the next
// texel, so GPU division rounding cannot flip an exact edge.
const TIE: f32 = 1.0 / 512.0;
struct Output {
    @builtin(position) position: vec4<f32>,
    @location(0) tint: vec4<f32>,
    @location(1) @interpolate(flat) clip: vec4<f32>, @location(2) @interpolate(flat) effects: vec2<u32>,
    @location(3) @interpolate(flat) origin_x: vec4<f32>, @location(4) @interpolate(flat) axis_y: vec2<f32>,
    @location(5) @interpolate(flat) source: vec4<f32>,
    // Normalized texture coordinate interpolated from the corners
    // (Filter::NearestSampled and LinearSampled).
    @location(6) uv: vec2<f32>,
}
@vertex fn vertex(@builtin(vertex_index) vertex: u32, @builtin(instance_index) instance: u32) -> Output {
    // Two triangles split along the top-left to bottom-right diagonal, in the
    // canvas's QuadVertexOrder.
    let number = (frame.order.x >> (2u * vertex)) & 3u;
    let q = quads[instance]; let p = vec2(f32(number & 1u), f32(number >> 1u));
    let logical = q.origin_x.xy + p.x * q.origin_x.zw + p.y * q.axis_y;
    let screen = frame.viewport.xy + logical / frame.size.xy * frame.viewport.zw;
    var clip = vec2(screen.x * 2. - 1., 1. - screen.y * 2.);
    let corner = q.corners[number];
    var uv = vec2(0.);
    if (q.effects.x & (1u << 20u)) != 0u {
        // As a standard sprite pipeline: normalized coordinates per vertex
        // (the corner's texel edge over the texture size, so u1 = (x + w) /
        // width).
        uv = q.source.xy + p * q.source.zw;
        if (q.effects.x & (1u << 22u)) == 0u { uv /= vec2<f32>(textureDimensions(image)); }
    }
    if frame.origin.z > 0. && ((q.effects.x & (1u << 20u)) != 0u || frame.order.y != 0u) {
        // And clip = position * (2 / extent) - 1.
        let position = frame.origin.xy + logical;
        clip = vec2(position.x * (2. / frame.origin.z) - 1., -(position.y * (2. / frame.origin.w) - 1.));
    }
    return Output(vec4(clip, 0., 1.), q.color * unpack4x8unorm(corner),
        q.clip, q.effects, q.origin_x, q.axis_y, q.source, uv);
}
@fragment fn fragment(input: Output) -> @location(0) vec4<f32> {
    // The quad position is solved from the pixel centre exactly as the CPU
    // reference does, not interpolated, so nearest sampling picks the same
    // texel on every GPU.
    let logical = (input.position.xy - frame.origin.xy) * frame.size.zw;
    if any(logical < input.clip.xy) || any(logical >= input.clip.zw) { discard; }
    let d = logical - input.origin_x.xy;
    let x = input.origin_x.zw; let y = input.axis_y;
    let det = x.x * y.y - x.y * y.x;
    let uv = vec2((d.x * y.y - d.y * y.x) / det, (x.x * d.y - x.y * d.x) / det);
    let t = input.source.xy + uv * input.source.zw;
    let size = vec2<i32>(textureDimensions(image));
    var texel: vec4<f32>;
    if (input.effects.x & (1u << 20u)) != 0u {
        texel = textureSampleLevel(image, image_sampler, input.uv, 0.);
    } else if (input.effects.x & (1u << 19u)) != 0u {
        texel = textureSampleLevel(image, image_sampler, t / vec2<f32>(size), 0.);
    } else {
        let low = max(vec2<i32>(floor(input.source.xy)), vec2<i32>(0));
        let high = min(vec2<i32>(ceil(input.source.xy + input.source.zw)), size) - vec2<i32>(1);
        let position = clamp(vec2<i32>(floor(t + TIE)), low, max(low, high));
        texel = textureLoad(image, position, 0);
        if (input.effects.x & 1u) != 0u {
            let index = i32(round(texel.r * 255.));
            if index == i32((input.effects.x >> 1u) & 511u)-1 || index == i32((input.effects.x >> 10u) & 511u)-1 { discard; }
            texel = textureLoad(palette,vec2<i32>(index,0),0);
        }
    }
    // Bit 21: a coverage texture, white with the red channel as alpha.
    if (input.effects.x & (1u << 21u)) != 0u { texel = vec4(1., 1., 1., texel.r); }
    let color = texel * input.tint;
    // effects.y: the byte threshold, then bit 8 for "exactly zero".
    if color.a * 255. + 0.00001 < f32(input.effects.y & 255u) { discard; }
    if (input.effects.y & 256u) != 0u && color.a <= 0. { discard; }
    return color;
}
