//! The files of a pack: shaders by path, and pictures decoded to RGBA8.
use quasar_frame::{GraphicsResult, error};

/// A pack image, decoded to RGBA8.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImageData {
    pub width: u32,
    pub height: u32,
    /// `width * height * 4` bytes, rows top to bottom.
    pub rgba: Vec<u8>,
}

impl ImageData {
    /// Reads a PNG and, with the feature `pictures`, what `quasar-pictures`
    /// reads.
    pub fn decode(file: &[u8]) -> Result<Self, String> {
        let (width, height, rgba) = decode_picture(file)?;
        Ok(Self {
            width,
            height,
            rgba,
        })
    }
}

/// Reads a pack's files: shaders by path, and images.
pub trait PackFiles {
    fn shader(&self, path: &str) -> GraphicsResult<String>;
    fn image(&self, path: &str) -> GraphicsResult<ImageData>;
}

/// Pack files in a directory (images are PNG).
pub struct PackDir(pub std::path::PathBuf);

impl PackFiles for PackDir {
    fn shader(&self, path: &str) -> GraphicsResult<String> {
        std::fs::read_to_string(self.0.join(path))
            .map_err(|e| error(format!("read shader {path}: {e}")))
    }
    fn image(&self, path: &str) -> GraphicsResult<ImageData> {
        let bytes = std::fs::read(self.0.join(path)).map_err(|e| e.to_string());
        ImageData::decode(&bytes.map_err(|e| error(format!("{path}: {e}")))?)
            .map_err(|e| error(format!("{path}: {e}")))
    }
}

/// Shaders from a function; no images.
pub(super) struct ShaderFn<F>(pub(super) F);

impl<F: Fn(&str) -> GraphicsResult<String>> PackFiles for ShaderFn<F> {
    fn shader(&self, path: &str) -> GraphicsResult<String> {
        (self.0)(path)
    }
    fn image(&self, path: &str) -> GraphicsResult<ImageData> {
        Err(error(format!(
            "image {path}: load the pipeline with DataPipeline::with_files to read images"
        )))
    }
}

/// The most memory that a picture may take: more than any texture needs.
const PICTURE_BYTES: usize = 1024 * 1024 * 1024;

/// A picture: its width, height and RGBA8 pixels.
pub type Picture = (u32, u32, Vec<u8>);

/// Reads a picture as RGBA8: a PNG and, with the feature `pictures`, what
/// `quasar-pictures` reads.
pub fn decode_picture(bytes: &[u8]) -> Result<Picture, String> {
    #[cfg(feature = "pictures")]
    if !bytes.starts_with(b"\x89PNG") {
        let picture =
            quasar_pictures::decode(bytes, PICTURE_BYTES as _).map_err(|e| e.to_string())?;
        return Ok((picture.width, picture.height, picture.rgba));
    }
    decode_png(bytes)
}

fn decode_png(bytes: &[u8]) -> Result<Picture, String> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().map_err(|e| e.to_string())?;
    let (width, height) = reader.info().size();
    if (width as usize).saturating_mul(height as usize) > PICTURE_BYTES / 4 {
        return Err(format!("{width} x {height} pixels are too many"));
    }
    let mut buf = vec![0; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).map_err(|e| e.to_string())?;
    let px = info.width as usize * info.height as usize;
    let rgba = match info.color_type {
        png::ColorType::Rgba => buf[..px * 4].to_vec(),
        png::ColorType::Rgb => buf[..px * 3]
            .as_chunks::<3>()
            .0
            .iter()
            .flat_map(|c| [c[0], c[1], c[2], 255])
            .collect(),
        png::ColorType::GrayscaleAlpha => buf[..px * 2]
            .as_chunks::<2>()
            .0
            .iter()
            .flat_map(|c| [c[0], c[0], c[0], c[1]])
            .collect(),
        png::ColorType::Grayscale => buf[..px].iter().flat_map(|&g| [g, g, g, 255]).collect(),
        png::ColorType::Indexed => return Err("unexpanded palette".into()),
    };
    Ok((info.width, info.height, rgba))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_that_says_it_is_huge_is_an_error() {
        let mut file = Vec::new();
        let mut writer = png::Encoder::new(&mut file, 60_000, 60_000)
            .write_header()
            .unwrap();
        writer.write_chunk(png::chunk::IDAT, &[]).unwrap();
        drop(writer);
        assert!(decode_picture(&file).unwrap_err().contains("too many"));
    }
}
