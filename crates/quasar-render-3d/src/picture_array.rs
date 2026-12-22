//! Pictures of any size as the layers of one texture.
use super::*;

/// A picture as RGBA8.
#[derive(Clone, Copy, Debug)]
pub struct Pixels<'a> {
    pub size: (u32, u32),
    pub rgba: &'a [u8],
}

/// The largest layers.
const LARGEST: u32 = 1024;

/// Puts `pictures` into the layers of one texture, all scaled to the size of
/// the largest, with smaller and smaller copies for what is far away. `color`
/// says whether they are colors, which are decoded from sRGB.
pub fn picture_array(
    gpu: &Gpu,
    pictures: &[Pixels<'_>],
    color: bool,
) -> GraphicsResult<TextureView> {
    if pictures.is_empty()
        || pictures
            .iter()
            .any(|p| p.rgba.len() as u64 != u64::from(p.size.0) * u64::from(p.size.1) * 4)
    {
        return Err(error("a picture's pixels don't fit its size"));
    }
    let widest = |side: fn((u32, u32)) -> u32| {
        let most = pictures.iter().map(|p| side(p.size)).max().unwrap_or(1);
        most.clamp(1, LARGEST).next_power_of_two()
    };
    let (w, h) = (widest(|s| s.0), widest(|s| s.1));
    let mips = w.max(h).ilog2() + 1;
    let texture = gpu.device.create_texture(&TextureDescriptor {
        label: Some("pictures"),
        size: Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: pictures.len() as u32,
        },
        mip_level_count: mips,
        sample_count: 1,
        dimension: TextureDimension::D2,
        format: if color {
            TextureFormat::Rgba8UnormSrgb
        } else {
            TextureFormat::Rgba8Unorm
        },
        usage: TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
        view_formats: &[],
    });
    for (layer, picture) in pictures.iter().enumerate() {
        let mut level = scaled(picture, w, h);
        let (mut w, mut h) = (w, h);
        for mip in 0..mips {
            gpu.queue.write_texture(
                TexelCopyTextureInfo {
                    texture: &texture,
                    mip_level: mip,
                    origin: Origin3d {
                        z: layer as u32,
                        ..Default::default()
                    },
                    aspect: TextureAspect::All,
                },
                &level,
                TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(w * 4),
                    rows_per_image: Some(h),
                },
                Extent3d {
                    width: w,
                    height: h,
                    depth_or_array_layers: 1,
                },
            );
            let half = (w.div_ceil(2), h.div_ceil(2));
            level = scaled(
                &Pixels {
                    size: (w, h),
                    rgba: &level,
                },
                half.0,
                half.1,
            );
            (w, h) = half;
        }
    }
    Ok(texture.create_view(&TextureViewDescriptor {
        dimension: Some(TextureViewDimension::D2Array),
        ..Default::default()
    }))
}

/// A picture in another size: the mean of the pixels that each new one
/// covers, weighed by how opaque they are.
fn scaled(picture: &Pixels<'_>, w: u32, h: u32) -> Vec<u8> {
    let (from_w, from_h) = picture.size;
    if (from_w, from_h) == (w, h) {
        return picture.rgba.to_vec();
    }
    let span = |i: u32, to: u32, from: u32| {
        let start = u64::from(i) * u64::from(from) / u64::from(to);
        let end = (u64::from(i + 1) * u64::from(from)).div_ceil(u64::from(to));
        start as usize..(end as usize).max(start as usize + 1)
    };
    let mut out = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            let mut sum = [0u32; 4];
            let mut count = 0;
            for v in span(y, h, from_h) {
                for u in span(x, w, from_w) {
                    let p = &picture.rgba[(v * from_w as usize + u) * 4..][..4];
                    let alpha = u32::from(p[3]);
                    for (s, c) in sum.iter_mut().zip(&p[..3]) {
                        *s += u32::from(*c) * alpha;
                    }
                    sum[3] += alpha;
                    count += 1;
                }
            }
            let all = sum[3];
            let mean = |s: u32| (s + all / 2).checked_div(all).unwrap_or(0) as u8;
            out.extend([
                mean(sum[0]),
                mean(sum[1]),
                mean(sum[2]),
                (all / count) as u8,
            ]);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_keep_their_colors_when_scaled() {
        // What is clear has no say in the color of what is left.
        let rgba = [200, 100, 50, 255, 0, 0, 0, 0];
        let picture = Pixels {
            size: (2, 1),
            rgba: &rgba,
        };
        assert_eq!(scaled(&picture, 1, 1), [200, 100, 50, 127]);
        assert_eq!(
            scaled(&picture, 4, 1)[..8],
            [200, 100, 50, 255, 200, 100, 50, 255]
        );
    }
}
