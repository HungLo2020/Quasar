//! Golden-image comparison.

use std::fmt;
use std::fs::File;
use std::io::BufWriter;
use std::path::{Path, PathBuf};

/// An RGBA8 image.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RgbaImage {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// Row-major RGBA8 pixels, `width * height * 4` bytes.
    pub pixels: Vec<u8>,
}

impl RgbaImage {
    /// Wraps pixels.
    ///
    /// # Panics
    /// If the buffer length does not match the size.
    pub fn new(width: u32, height: u32, pixels: Vec<u8>) -> Self {
        assert_eq!(
            pixels.len(),
            width as usize * height as usize * 4,
            "RGBA8 buffer size"
        );
        Self {
            width,
            height,
            pixels,
        }
    }

    /// Reads a PNG (RGBA8 or RGB8).
    pub fn load_png(path: &Path) -> Result<Self, String> {
        let file = File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let mut decoder = png::Decoder::new(std::io::BufReader::new(file));
        decoder.set_transformations(png::Transformations::EXPAND);
        let mut reader = decoder.read_info().map_err(|e| e.to_string())?;
        let mut buf = vec![0; reader.output_buffer_size()];
        let info = reader.next_frame(&mut buf).map_err(|e| e.to_string())?;
        buf.truncate(info.buffer_size());
        let pixels = match info.color_type {
            png::ColorType::Rgba => buf,
            png::ColorType::Rgb => buf
                .chunks(3)
                .flat_map(|c| [c[0], c[1], c[2], 255])
                .collect(),
            other => return Err(format!("unsupported PNG colour type {other:?}")),
        };
        Ok(Self::new(info.width, info.height, pixels))
    }

    /// Writes a PNG.
    pub fn save_png(&self, path: &Path) -> Result<(), String> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        let file = File::create(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let mut encoder = png::Encoder::new(BufWriter::new(file), self.width, self.height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().map_err(|e| e.to_string())?;
        writer
            .write_image_data(&self.pixels)
            .map_err(|e| e.to_string())
    }
}

/// How different two images may be and still match.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tolerance {
    /// A pixel differs when any channel differs by more than this.
    pub channel: u8,
    /// Fraction of pixels (0..=1) allowed to differ.
    pub max_differing: f64,
}

impl Tolerance {
    /// Pixel-identical (the parity bar).
    pub const EXACT: Self = Self {
        channel: 0,
        max_differing: 0.0,
    };
}

/// One differing pixel ([`ImageDiff::first_differing`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PixelDiff {
    pub x: u32,
    pub y: u32,
    pub expected: [u8; 4],
    pub actual: [u8; 4],
}

impl fmt::Display for PixelDiff {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "({}, {}) expected {:?} actual {:?}",
            self.x, self.y, self.expected, self.actual
        )
    }
}

/// How many differing pixels [`ImageDiff`] keeps.
pub const PIXEL_DIFF_SAMPLES: usize = 8;

/// The result of comparing two images.
#[derive(Clone, Debug, PartialEq)]
pub struct ImageDiff {
    /// Pixels beyond the channel tolerance.
    pub differing: u64,
    /// Total pixels.
    pub total: u64,
    /// Largest channel difference seen.
    pub max_channel: u8,
    /// Whether the sizes differ (then nothing else is compared).
    pub size_mismatch: bool,
    /// The first differing pixels in row order (at most
    /// [`PIXEL_DIFF_SAMPLES`]), so a failure reads in a terminal or CI log.
    pub first_differing: Vec<PixelDiff>,
}

impl ImageDiff {
    /// Compares `actual` with `expected`.
    pub fn compare(
        expected: &RgbaImage,
        actual: &RgbaImage,
        tolerance: Tolerance,
    ) -> (Self, RgbaImage) {
        if (expected.width, expected.height) != (actual.width, actual.height) {
            let diff = Self {
                differing: 0,
                total: 0,
                max_channel: 255,
                size_mismatch: true,
                first_differing: Vec::new(),
            };
            return (diff, actual.clone());
        }
        let mut differing = 0;
        let mut max_channel = 0;
        let mut map = Vec::with_capacity(actual.pixels.len());
        let mut first_differing = Vec::new();
        for (i, (e, a)) in expected
            .pixels
            .chunks(4)
            .zip(actual.pixels.chunks(4))
            .enumerate()
        {
            let d = e
                .iter()
                .zip(a)
                .map(|(x, y)| x.abs_diff(*y))
                .max()
                .unwrap_or(0);
            max_channel = max_channel.max(d);
            if d > tolerance.channel {
                differing += 1;
                if first_differing.len() < PIXEL_DIFF_SAMPLES {
                    first_differing.push(PixelDiff {
                        x: i as u32 % actual.width,
                        y: i as u32 / actual.width,
                        expected: e.try_into().unwrap_or_default(),
                        actual: a.try_into().unwrap_or_default(),
                    });
                }
                map.extend_from_slice(&[255, 0, 255, 255]);
            } else {
                // Matching pixels dimmed, so differences stand out.
                map.extend_from_slice(&[a[0] / 4, a[1] / 4, a[2] / 4, 255]);
            }
        }
        let diff = Self {
            differing,
            total: u64::from(actual.width) * u64::from(actual.height),
            max_channel,
            size_mismatch: false,
            first_differing,
        };
        (diff, RgbaImage::new(actual.width, actual.height, map))
    }

    /// Whether the diff is within `tolerance`.
    pub fn passes(&self, tolerance: Tolerance) -> bool {
        !self.size_mismatch
            && (self.differing as f64) <= tolerance.max_differing * self.total as f64
    }
}

impl fmt::Display for ImageDiff {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.size_mismatch {
            return f.write_str("image sizes differ");
        }
        write!(
            f,
            "{} of {} pixels differ (max channel difference {})",
            self.differing, self.total, self.max_channel
        )?;
        for pixel in &self.first_differing {
            write!(f, "\n  {pixel}")?;
        }
        if self.differing > self.first_differing.len() as u64 {
            write!(
                f,
                "\n  ... {} more",
                self.differing - self.first_differing.len() as u64
            )?;
        }
        Ok(())
    }
}

/// A golden image on disk.
///
/// [`check`](Self::check) compares an image against `<dir>/<name>.png`. When
/// the environment variable `QUASAR_BLESS=1` is set, or the golden file does
/// not exist and `QUASAR_BLESS=new`, the image is written as the new golden.
/// On a mismatch the actual image and a diff map are written next to it as
/// `<name>.actual.png` and `<name>.diff.png`.
#[derive(Clone, Debug)]
pub struct GoldenImage {
    path: PathBuf,
    tolerance: Tolerance,
}

impl GoldenImage {
    /// The golden image `<dir>/<name>.png`.
    pub fn new(dir: impl AsRef<Path>, name: &str, tolerance: Tolerance) -> Self {
        Self {
            path: dir.as_ref().join(format!("{name}.png")),
            tolerance,
        }
    }

    /// Compares `actual` with the golden image.
    pub fn check(&self, actual: &RgbaImage) -> Result<ImageDiff, String> {
        let bless = std::env::var("QUASAR_BLESS").unwrap_or_default();
        if bless == "1" || (bless == "new" && !self.path.exists()) {
            actual.save_png(&self.path)?;
            return Ok(ImageDiff {
                differing: 0,
                total: u64::from(actual.width) * u64::from(actual.height),
                max_channel: 0,
                size_mismatch: false,
                first_differing: Vec::new(),
            });
        }
        let expected = RgbaImage::load_png(&self.path)?;
        let (diff, map) = ImageDiff::compare(&expected, actual, self.tolerance);
        if diff.passes(self.tolerance) {
            return Ok(diff);
        }
        let stem = self.path.with_extension("");
        actual.save_png(&stem.with_extension("actual.png"))?;
        map.save_png(&stem.with_extension("diff.png"))?;
        Err(format!("{}: {diff}", self.path.display()))
    }
}
