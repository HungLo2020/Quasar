//! CPU reference snapshots for headless CLI use and GPU conformance comparisons.
//! Native games submit the same Canvas to Renderer2D; this is never their presenter.
//!
//! Sampling contract (the GPU shader does the same): each target pixel
//! centre is mapped back into the quad's own axes `(u, v)`, and the texel
//! position is `source.xy + (u, v) * source.size`. Nearest sampling takes
//! `floor(position + 1/512)`, clamped to the source rectangle, so a pixel
//! centre exactly on a texel edge (fractional scales) takes the texel to
//! the right or below on every GPU. At integer scales with integer
//! positions no pixel centre lies on an edge, so sprites are exact copies.
//! `Filter::NearestSampled` uses the GPU's nearest sampler at the
//! interpolated coordinate instead; here it takes `floor(position)` clamped
//! to the texture, which is close to but not bit-exact with a GPU.
//! `Filter::LinearSampled` is the same for bilinear filtering and draws
//! like `Filter::Linear` here.
use crate::canvas::{QuadMask, Weight};
use crate::texture::Texels;
use crate::{BlendMode, Canvas, Color, CustomPass, Filter, Result, Textures};
/// Ties within this many texels of a texel edge go to the next texel.
pub const TEXEL_TIE: f32 = 1.0 / 512.0;
pub fn rasterize(canvas: &Canvas, textures: &Textures) -> Result<Vec<u8>> {
    rasterize_with_filter(canvas, textures, Filter::Nearest)
}
pub fn rasterize_with_filter(
    canvas: &Canvas,
    textures: &Textures,
    filter: Filter,
) -> Result<Vec<u8>> {
    rasterize_with_passes(canvas, textures, filter, |_, _| {})
}
/// Like [`rasterize_with_filter`], calling `pass` at each custom pass with
/// the RGBA pixels drawn so far (canvas size, row-major) to change in
/// place, between the quads before and after it.
pub fn rasterize_with_passes(
    canvas: &Canvas,
    textures: &Textures,
    filter: Filter,
    mut pass: impl FnMut(&CustomPass, &mut [u8]),
) -> Result<Vec<u8>> {
    canvas.validate(textures)?;
    if canvas.passes.windows(2).any(|w| w[0].at > w[1].at)
        || canvas
            .passes
            .last()
            .is_some_and(|p| p.at > canvas.quads.len())
    {
        return Err(crate::invalid("custom passes out of draw order"));
    }
    let mut passes = canvas.passes.iter().peekable();
    let mut pixels = canvas
        .clear
        .0
        .repeat((canvas.width * canvas.height) as usize);
    let mut masks = canvas
        .uses_pixel_masks()
        .then(|| vec![0u8; (canvas.width * canvas.height) as usize]);
    // Canvas units per pixel (1 without a projection).
    let extent = canvas.extent();
    let unit = [
        extent[0] / canvas.width as f32,
        extent[1] / canvas.height as f32,
    ];
    for (index, q) in canvas.quads.iter().enumerate() {
        while let Some(p) = passes.next_if(|p| p.at <= index) {
            pass(p, &mut pixels);
        }
        let image = textures
            .texels(q.texture)
            .ok_or_else(|| crate::invalid("GPU-only texture has no CPU reference pixels"))?;
        let source = q.texels((image.width, image.height));
        let det = q.x[0] * q.y[1] - q.x[1] * q.y[0];
        if det.abs() < 1e-12 {
            continue;
        }
        let xs = [
            q.origin[0],
            q.origin[0] + q.x[0],
            q.origin[0] + q.y[0],
            q.origin[0] + q.x[0] + q.y[0],
        ];
        let ys = [
            q.origin[1],
            q.origin[1] + q.x[1],
            q.origin[1] + q.y[1],
            q.origin[1] + q.x[1] + q.y[1],
        ];
        let bounds = q.clip.bounds();
        let min_x = (xs.into_iter().fold(f32::INFINITY, f32::min).max(bounds[0]) / unit[0])
            .floor()
            .max(0.0) as u32;
        let max_x = (xs
            .into_iter()
            .fold(f32::NEG_INFINITY, f32::max)
            .min(bounds[2])
            / unit[0])
            .ceil()
            .min(canvas.width as f32)
            .max(0.0) as u32;
        let min_y = (ys.into_iter().fold(f32::INFINITY, f32::min).max(bounds[1]) / unit[1])
            .floor()
            .max(0.0) as u32;
        let max_y = (ys
            .into_iter()
            .fold(f32::NEG_INFINITY, f32::max)
            .min(bounds[3])
            / unit[1])
            .ceil()
            .min(canvas.height as f32)
            .max(0.0) as u32;
        for y in min_y..max_y {
            for x in min_x..max_x {
                let px = (x as f32 + 0.5) * unit[0];
                let py = (y as f32 + 0.5) * unit[1];
                if px < bounds[0] || py < bounds[1] || px >= bounds[2] || py >= bounds[3] {
                    continue;
                }
                let dx = px - q.origin[0];
                let dy = py - q.origin[1];
                let u = (dx * q.y[1] - dy * q.y[0]) / det;
                let v = (q.x[0] * dy - q.x[1] * dx) / det;
                if !(0.0..1.0).contains(&u) || !(0.0..1.0).contains(&v) {
                    continue;
                }
                let tx = source.x + u * source.width;
                let ty = source.y + v * source.height;
                let quad_filter = match q.palette {
                    Some(_) => Filter::Nearest,
                    None => q.filter.unwrap_or(filter),
                };
                let mut texel = match quad_filter {
                    Filter::Linear | Filter::LinearSampled => sample(image, tx, ty, Filter::Linear),
                    // The hardware rule: floor of the coordinate, clamped
                    // to the texture's edge only (close to, not bit-exact
                    // with, a GPU's interpolation).
                    Filter::NearestSampled => sample(image, tx, ty, Filter::Nearest),
                    Filter::Nearest => {
                        let texel = |t: f32, low: f32, size: f32, max: u32| {
                            let low_i = (low.floor() as i32).max(0);
                            let high = ((low + size).ceil() as i32).min(max as i32) - 1;
                            ((t + TEXEL_TIE).floor() as i32).clamp(low_i, high.max(low_i))
                        };
                        let x = texel(tx, source.x, source.width, image.width);
                        let y = texel(ty, source.y, source.height, image.height);
                        sample(image, x as f32 + 0.5, y as f32 + 0.5, Filter::Nearest)
                    }
                };
                if let Some(p) = q.palette {
                    let index = texel[0] as u8;
                    if p.transparent_index == Some(index) || q.pixels.exclude_index == Some(index) {
                        continue;
                    }
                    let palette = textures
                        .texels(p.texture)
                        .ok_or_else(|| crate::invalid("GPU-only palette has no CPU pixels"))?;
                    texel = sample(palette, index as f32 + 0.5, 0.5, Filter::Nearest);
                } else if image.bytes == 1 {
                    texel = [255.0, 255.0, 255.0, texel[0]];
                }
                let tint = corner_tint(q.color, q.corners, u, v);
                let mut src: [f32; 4] = std::array::from_fn(|i| texel[i] * tint[i]);
                if src[3] < q.pixels.alpha_min as f32
                    || (q.pixels.discard_zero_alpha && src[3] <= 0.0)
                {
                    continue;
                }
                let shown = match q.mask {
                    Some(mask) => mask_alpha(&canvas.masks[mask.0 as usize], textures, [px, py])?,
                    None => 1.0,
                };
                if shown <= 0.0 {
                    continue;
                }
                src = weigh(q.blend.weight(), src, shown);
                if let Some(masks) = &mut masks {
                    let mask = &mut masks[(y * canvas.width + x) as usize];
                    if *mask & q.pixels.read_mask != q.pixels.reference & q.pixels.read_mask {
                        continue;
                    }
                    *mask =
                        (*mask & !q.pixels.write_mask) | (q.pixels.reference & q.pixels.write_mask);
                }
                if !q.pixels.color_write {
                    continue;
                }
                let index = ((y * canvas.width + x) * 4) as usize;
                let dst: [f32; 4] = std::array::from_fn(|c| pixels[index + c] as f32);
                let out = blend(q.blend, src, dst);
                for c in 0..4 {
                    pixels[index + c] = out[c].round().clamp(0.0, 255.0) as u8;
                }
            }
        }
    }
    for p in passes {
        pass(p, &mut pixels);
    }
    Ok(pixels)
}
/// How much a mask lets through at a point of the canvas, 0..1.
fn mask_alpha(mask: &QuadMask, textures: &Textures, [px, py]: [f32; 2]) -> Result<f32> {
    let (x, y) = (mask.x, mask.y);
    let det = x[0] * y[1] - x[1] * y[0];
    if det.abs() < 1e-12 {
        return Ok(0.0);
    }
    let (dx, dy) = (px - mask.origin[0], py - mask.origin[1]);
    let u = (dx * y[1] - dy * y[0]) / det;
    let v = (x[0] * dy - x[1] * dx) / det;
    if !(0.0..1.0).contains(&u) || !(0.0..1.0).contains(&v) {
        return Ok(0.0);
    }
    let image = textures
        .texels(mask.texture)
        .ok_or_else(|| crate::invalid("GPU-only mask has no CPU reference pixels"))?;
    let source = mask.source_in((image.width, image.height));
    // Half a texel inside the source: its neighbours don't bleed in.
    let inside = |t: f32, low: f32, size: f32| {
        let half = 0.5f32.min(size * 0.5);
        (low + t * size).clamp(low + half, low + size - half)
    };
    let tx = inside(u, source.x, source.width);
    let ty = inside(v, source.y, source.height);
    let texel = sample(image, tx, ty, Filter::Linear);
    let channel = if image.bytes == 1 { texel[0] } else { texel[3] };
    Ok(channel / 255.0)
}
/// A colour before it is blended where a mask shows `shown` of it.
fn weigh(weight: Weight, mut src: [f32; 4], shown: f32) -> [f32; 4] {
    src[3] *= shown;
    let a = src[3] / 255.0;
    for c in &mut src[..3] {
        *c = match weight {
            Weight::Plain => *c,
            Weight::Color => *c * shown,
            Weight::White => 255.0 + (*c - 255.0) * shown,
            Weight::Squared => *c * shown.sqrt(),
            Weight::Alpha => *c * a,
        };
    }
    src
}
/// Tint (0..1 per channel) at `(u, v)` in the quad: `color` times the
/// corner colours, interpolated over the triangle `(u, v)` falls in (the
/// quad is split along its top-left to bottom-right diagonal).
fn corner_tint(color: Color, corners: Option<[Color; 4]>, u: f32, v: f32) -> [f32; 4] {
    let base = color.0.map(|c| c as f32 / 255.0);
    let Some([tl, tr, bl, br]) = corners else {
        return base;
    };
    let (a, b, c, wa, wb, wc) = if u >= v {
        (tl, tr, br, 1.0 - u, u - v, v)
    } else {
        (tl, bl, br, 1.0 - v, v - u, u)
    };
    std::array::from_fn(|i| {
        base[i] * (wa * a.0[i] as f32 + wb * b.0[i] as f32 + wc * c.0[i] as f32) / 255.0
    })
}
/// `src` and `dst` are 0..255 per channel; see [`BlendMode`]. The named
/// modes keep their closed forms; the others evaluate their factors.
fn blend(mode: BlendMode, src: [f32; 4], dst: [f32; 4]) -> [f32; 4] {
    let a = src[3] / 255.0;
    std::array::from_fn(|c| match (mode, c) {
        (BlendMode::Alpha, 3) => src[3] + dst[3] * (1.0 - a),
        (BlendMode::Alpha, _) => src[c] * a + dst[c] * (1.0 - a),
        (BlendMode::Replace, _) => src[c],
        (BlendMode::Additive, _) => src[c] * a + dst[c],
        (BlendMode::Invert, 3) => src[3],
        (BlendMode::Invert, _) => src[c] * (1.0 - dst[c] / 255.0) + dst[c] * (1.0 - src[c] / 255.0),
        (BlendMode::Multiply, 3) => dst[3],
        (BlendMode::Multiply, _) => src[c] * dst[c] / 255.0,
        (mode, _) => match mode.factors() {
            Some(factors) => blend_factors(factors, src, dst, c),
            None => src[c],
        },
    })
}
/// One channel of a factor blend, 0..255 in and out.
fn blend_factors(factors: crate::BlendFactors, src: [f32; 4], dst: [f32; 4], c: usize) -> f32 {
    use crate::{BlendFactor as F, BlendOperation as Op};
    let component = if c == 3 { factors.alpha } else { factors.color };
    let s = src.map(|v| v / 255.0);
    let d = dst.map(|v| v / 255.0);
    let weight = |f: F| match f {
        F::Zero => 0.0,
        F::One => 1.0,
        F::Src => s[c],
        F::OneMinusSrc => 1.0 - s[c],
        F::SrcAlpha => s[3],
        F::OneMinusSrcAlpha => 1.0 - s[3],
        F::Dst => d[c],
        F::OneMinusDst => 1.0 - d[c],
        F::DstAlpha => d[3],
        F::OneMinusDstAlpha => 1.0 - d[3],
    };
    let a = s[c] * weight(component.src_factor);
    let b = d[c] * weight(component.dst_factor);
    let out = match component.operation {
        Op::Add => a + b,
        Op::Subtract => a - b,
        Op::ReverseSubtract => b - a,
        Op::Min => s[c].min(d[c]),
        Op::Max => s[c].max(d[c]),
    };
    out.clamp(0.0, 1.0) * 255.0
}
/// One texel, 0..255 per channel; a coverage texture reads as `(r, 0, 0,
/// 255)`, as the GPU samples it.
fn sample(image: Texels<'_>, x: f32, y: f32, filter: Filter) -> [f32; 4] {
    let pixel = |x: i32, y: i32| {
        let index = ((y.clamp(0, image.height as i32 - 1) as u32 * image.width
            + x.clamp(0, image.width as i32 - 1) as u32)
            * image.bytes) as usize;
        match image.data[index..] {
            [r, ..] if image.bytes == 1 => [r as f32, 0.0, 0.0, 255.0],
            [r, g, b, a, ..] => [r, g, b, a].map(f32::from),
            _ => unreachable!("texel inside the image"),
        }
    };
    if filter != Filter::Linear {
        return pixel(x.floor() as i32, y.floor() as i32);
    }
    let x = x - 0.5;
    let y = y - 0.5;
    let a = x - x.floor();
    let b = y - y.floor();
    let p = pixel(x.floor() as i32, y.floor() as i32);
    let q = pixel(x.floor() as i32 + 1, y.floor() as i32);
    let r = pixel(x.floor() as i32, y.floor() as i32 + 1);
    let s = pixel(x.floor() as i32 + 1, y.floor() as i32 + 1);
    std::array::from_fn(|i| {
        p[i] * (1.0 - a) * (1.0 - b) + q[i] * a * (1.0 - b) + r[i] * (1.0 - a) * b + s[i] * a * b
    })
}
