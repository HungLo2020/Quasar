//! Decoding and shrinking one picture.
use crate::PictureError;
use image::{DynamicImage, ImageDecoder, ImageReader, Limits};
use std::io::Cursor;

/// How a picture goes into a box of another shape.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum Fit {
    /// All of it, with room left at two sides.
    #[default]
    Contain,
    /// The box filled, with two sides of the picture cut off.
    Cover,
}

/// Straight-alpha RGBA, 4 bytes a pixel, top row first.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Pixels {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// Reads a PNG or JPEG file, turned the way its camera says. `limit` is the
/// most memory it may take, in bytes.
pub fn decode(bytes: &[u8], limit: u64) -> Result<Pixels, PictureError> {
    let bad = |error: image::ImageError| PictureError::new(error.to_string());
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|error| PictureError::new(error.to_string()))?;
    let mut limits = Limits::default();
    limits.max_alloc = Some(limit);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().map_err(bad)?;
    let (width, height) = decoder.dimensions();
    if u64::from(width) * u64::from(height) * 4 > limit {
        return Err(PictureError::new(format!(
            "{width} by {height} pixels is more than the limit"
        )));
    }
    let orientation = decoder.orientation().map_err(bad)?;
    let mut picture = DynamicImage::from_decoder(decoder).map_err(bad)?;
    picture.apply_orientation(orientation);
    let picture = picture.into_rgba8();
    Ok(Pixels {
        width: picture.width(),
        height: picture.height(),
        rgba: picture.into_raw(),
    })
}

/// Shrinks a picture to fit a box in pixels, averaging every pixel that falls
/// under each new one. A picture smaller than the box keeps its size.
pub fn shrink(picture: Pixels, size: (u32, u32), fit: Fit) -> Pixels {
    let (width, height) = (f64::from(picture.width), f64::from(picture.height));
    let (box_width, box_height) = (f64::from(size.0.max(1)), f64::from(size.1.max(1)));
    let (across, down) = (box_width / width, box_height / height);
    let scale = match fit {
        Fit::Contain => across.min(down),
        Fit::Cover => across.max(down),
    };
    // The part of the picture that shows, in its own pixels.
    let shown = match fit {
        Fit::Contain => (width, height),
        Fit::Cover => (box_width / scale, box_height / scale),
    };
    let scale = scale.min(1.0);
    let pixels = |length: f64, most: u32| ((length * scale).round() as u32).clamp(1, most);
    let out = (
        pixels(shown.0, picture.width),
        pixels(shown.1, picture.height),
    );
    if out == (picture.width, picture.height) {
        return picture;
    }
    let columns = spans((width - shown.0) / 2.0, shown.0, out.0, picture.width);
    let rows = spans((height - shown.1) / 2.0, shown.1, out.1, picture.height);

    // Colours are averaged with alpha multiplied in, so that see-through
    // pixels do not bleed theirs into the edge.
    let line = out.0 as usize * 4;
    let mut sums = vec![0f32; line * out.1 as usize];
    let mut shrunk = vec![0f32; line];
    let mut at = usize::MAX;
    for (sums, parts) in sums.chunks_exact_mut(line).zip(&rows) {
        for &(row, weight) in parts {
            if row != at {
                at = row;
                let stride = picture.width as usize * 4;
                let source = &picture.rgba[row * stride..][..stride];
                shrink_row(source, &columns, &mut shrunk);
            }
            for (sum, value) in sums.iter_mut().zip(&shrunk) {
                *sum += value * weight;
            }
        }
    }
    let rgba = sums
        .as_chunks::<4>()
        .0
        .iter()
        .flat_map(|&[r, g, b, a]| {
            let byte = |value: f32| (value + 0.5) as u8;
            let color = |value: f32| if a > 0.0 { byte(value / a) } else { 0 };
            [color(r), color(g), color(b), byte(a * 255.0)]
        })
        .collect();
    Pixels {
        width: out.0,
        height: out.1,
        rgba,
    }
}

/// For each new pixel along one side: the old ones under it and how much of
/// it each covers, adding up to 1.
fn spans(start: f64, length: f64, count: u32, limit: u32) -> Vec<Vec<(usize, f32)>> {
    let step = length / f64::from(count);
    (0..count)
        .map(|index| {
            let from = (start + step * f64::from(index)).max(0.0);
            let to = (from + step).min(f64::from(limit));
            let last = (to.ceil() as usize).min(limit as usize);
            let mut parts: Vec<(usize, f32)> = (from as usize..last)
                .map(|old| {
                    let covered = to.min(old as f64 + 1.0) - from.max(old as f64);
                    (old, covered as f32)
                })
                .filter(|(_, covered)| *covered > 1e-4)
                .collect();
            let sum: f32 = parts.iter().map(|part| part.1).sum();
            for part in &mut parts {
                part.1 /= sum;
            }
            parts
        })
        .collect()
}

fn shrink_row(source: &[u8], columns: &[Vec<(usize, f32)>], out: &mut [f32]) {
    for (out, parts) in out.as_chunks_mut::<4>().0.iter_mut().zip(columns) {
        let mut sum = [0f32; 4];
        for &(column, weight) in parts {
            let pixel = &source[column * 4..][..4];
            let alpha = f32::from(pixel[3]) / 255.0 * weight;
            for channel in 0..3 {
                sum[channel] += f32::from(pixel[channel]) * alpha;
            }
            sum[3] += alpha;
        }
        *out = sum;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(width: u32, height: u32, color: impl Fn(u32, u32) -> [u8; 4]) -> Pixels {
        let rgba = (0..height)
            .flat_map(|y| (0..width).map(move |x| (x, y)))
            .flat_map(|(x, y)| color(x, y))
            .collect();
        Pixels {
            width,
            height,
            rgba,
        }
    }

    #[test]
    fn sizes_follow_the_fit_and_never_grow() {
        let size = |from: (u32, u32), to, fit| {
            let small = shrink(picture(from.0, from.1, |_, _| [9; 4]), to, fit);
            assert_eq!(small.rgba.len() as u32, small.width * small.height * 4);
            (small.width, small.height)
        };
        assert_eq!(size((400, 200), (100, 100), Fit::Contain), (100, 50));
        assert_eq!(size((400, 200), (100, 100), Fit::Cover), (100, 100));
        assert_eq!(size((40, 20), (100, 100), Fit::Contain), (40, 20));
        // Cut to the box's shape, at its own size.
        assert_eq!(size((40, 20), (100, 100), Fit::Cover), (20, 20));
        assert_eq!(size((5000, 1), (10, 10), Fit::Contain), (10, 1));
        assert_eq!(size((3, 3), (0, 0), Fit::Cover), (1, 1));
        assert_eq!(size((333, 777), (101, 57), Fit::Cover), (101, 57));
    }

    #[test]
    fn every_pixel_counts_and_cover_keeps_the_middle() {
        // Fine stripes come out even, not as whichever line was hit.
        let stripes = picture(90, 90, |x, _| {
            let shade = if x % 2 == 0 { 0 } else { 200 };
            [shade, shade, shade, 255]
        });
        let small = shrink(stripes, (9, 9), Fit::Contain);
        assert!(
            small.rgba.as_chunks::<4>().0.iter().all(|p| p[0] == 100),
            "{small:?}"
        );
        let thirds = picture(30, 10, |x, _| match x / 10 {
            0 => [255, 0, 0, 255],
            1 => [0, 255, 0, 255],
            _ => [0, 0, 255, 255],
        });
        let small = shrink(thirds, (5, 5), Fit::Cover);
        assert!(
            small
                .rgba
                .as_chunks::<4>()
                .0
                .iter()
                .all(|p| *p == [0, 255, 0, 255])
        );
    }

    #[test]
    fn hidden_colours_do_not_bleed() {
        let edge = picture(8, 8, |x, _| {
            if x < 4 {
                [200, 100, 50, 255]
            } else {
                [0, 255, 0, 0]
            }
        });
        let small = shrink(edge, (1, 1), Fit::Contain);
        assert_eq!(small.rgba, [200, 100, 50, 128]);
    }
}
