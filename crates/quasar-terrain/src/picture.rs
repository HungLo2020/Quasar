//! Height maps: grey pictures where white is high.
use crate::grounds::{TerrainError, problem};
use std::path::Path;

/// A grey picture as heights from 0 (black) to 1 (white).
#[derive(Clone, Debug, PartialEq)]
pub struct HeightPicture {
    width: usize,
    height: usize,
    values: Vec<u16>,
}

impl HeightPicture {
    /// A picture made in code: `values` from left to right, top to bottom.
    pub fn new(width: usize, height: usize, values: Vec<u16>) -> Result<Self, TerrainError> {
        if width < 2 || height < 2 || values.len() != width * height {
            return problem("a height picture is at least 2 by 2, with a value for each pixel");
        }
        Ok(Self {
            width,
            height,
            values,
        })
    }

    /// Reads a PNG. 16 bits give smooth ground; 8 bits show steps. Of a
    /// colored picture the red counts.
    pub fn read(bytes: &[u8]) -> Result<Self, TerrainError> {
        let e = |e: png::DecodingError| TerrainError(e.to_string());
        let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
        decoder.set_transformations(png::Transformations::EXPAND);
        let mut reader = decoder.read_info().map_err(e)?;
        let size = reader.output_buffer_size();
        let mut data = vec![0; size];
        let info = reader.next_frame(&mut data).map_err(e)?;
        let channels = info.color_type.samples();
        let line = |row: &[u8]| -> Vec<u16> {
            match info.bit_depth {
                png::BitDepth::Sixteen => row
                    .chunks_exact(2 * channels)
                    .map(|p| u16::from_be_bytes([p[0], p[1]]))
                    .collect(),
                _ => row
                    .chunks_exact(channels)
                    .map(|p| u16::from(p[0]) * 257)
                    .collect(),
            }
        };
        let values = data[..info.buffer_size()]
            .chunks_exact(info.line_size)
            .flat_map(line)
            .collect();
        Self::new(info.width as usize, info.height as usize, values)
    }

    pub fn load(path: &Path) -> Result<Self, TerrainError> {
        std::fs::read(path)
            .map_err(|e| TerrainError(e.to_string()))
            .and_then(|bytes| Self::read(&bytes))
    }

    /// It as a 16-bit PNG.
    pub fn to_png(&self) -> Result<Vec<u8>, TerrainError> {
        let e = |e: png::EncodingError| TerrainError(e.to_string());
        let mut out = Vec::new();
        let mut encoder = png::Encoder::new(&mut out, self.width as u32, self.height as u32);
        encoder.set_color(png::ColorType::Grayscale);
        encoder.set_depth(png::BitDepth::Sixteen);
        let bytes: Vec<u8> = self.values.iter().flat_map(|v| v.to_be_bytes()).collect();
        let mut writer = encoder.write_header().map_err(e)?;
        writer.write_image_data(&bytes).map_err(e)?;
        writer.finish().map_err(e)?;
        Ok(out)
    }

    /// How many pixels wide and high it is.
    pub fn size(&self) -> [usize; 2] {
        [self.width, self.height]
    }

    fn at(&self, x: isize, y: isize) -> f32 {
        let x = x.clamp(0, self.width as isize - 1) as usize;
        let y = y.clamp(0, self.height as isize - 1) as usize;
        f32::from(self.values[y * self.width + x]) / 65535.0
    }

    /// The height at `u`, `v` from 0 to 1 across the picture, curved
    /// smoothly between the pixels.
    pub fn sample(&self, u: f32, v: f32) -> f32 {
        let x = u.clamp(0.0, 1.0) * (self.width - 1) as f32;
        let y = v.clamp(0.0, 1.0) * (self.height - 1) as f32;
        let (left, top) = (x.floor(), y.floor());
        let curve = |t: f32| {
            let (t2, t3) = (t * t, t * t * t);
            [
                -0.5 * t3 + t2 - 0.5 * t,
                1.5 * t3 - 2.5 * t2 + 1.0,
                -1.5 * t3 + 2.0 * t2 + 0.5 * t,
                0.5 * t3 - 0.5 * t2,
            ]
        };
        let (across, down) = (curve(x - left), curve(y - top));
        let mut sum = 0.0;
        for (j, d) in down.iter().enumerate() {
            for (i, a) in across.iter().enumerate() {
                sum += a
                    * d
                    * self.at(
                        left as isize + i as isize - 1,
                        top as isize + j as isize - 1,
                    );
            }
        }
        sum.clamp(0.0, 1.0)
    }
}
