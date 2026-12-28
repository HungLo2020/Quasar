//! Reading one picture.
use crate::{PictureError, Pixels};
use image::{DynamicImage, ImageDecoder, ImageError, ImageFormat, ImageReader, Limits};
#[cfg(feature = "packed")]
use std::io::Read;
use std::io::{BufRead, Cursor, Seek};

/// The formats, by the ends of their file names.
const FORMATS: [(ImageFormat, &[&str], bool); 5] = [
    (ImageFormat::Png, &["png"], true),
    (ImageFormat::Jpeg, &["jpg", "jpeg"], true),
    (ImageFormat::WebP, &["webp"], cfg!(feature = "webp")),
    (ImageFormat::Gif, &["gif"], cfg!(feature = "gif")),
    (ImageFormat::Bmp, &["bmp"], cfg!(feature = "bmp")),
];

/// Whether a file with this ending ("webp") can be read: PNG, JPEG, and what
/// the features `webp`, `gif` and `bmp` add. The contents decide in the end,
/// not the name.
pub fn can_read(extension: &str) -> bool {
    FORMATS
        .iter()
        .any(|(_, names, on)| *on && names.iter().any(|n| n.eq_ignore_ascii_case(extension)))
}

/// Reads a picture, turned the way its camera says; of an animation, the
/// first picture. `limit` is the most memory the result may take, in bytes;
/// reading a picture with 16 bits a color needs up to three times as much.
/// With the feature `packed` it also unpacks a [`PackedPicture`](crate::PackedPicture).
pub fn decode(bytes: &[u8], limit: u64) -> Result<Pixels, PictureError> {
    #[cfg(feature = "packed")]
    if crate::PackedPicture::is(bytes) {
        let packed =
            crate::PackedPicture::read(bytes, usize::try_from(limit).unwrap_or(usize::MAX))?;
        return Ok(packed.unpack(0));
    }
    let mut decoder = decoder(Cursor::new(bytes), limit)?;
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

/// The width and height that [`decode`] would give, from the start of the
/// file.
pub fn size(
    #[cfg_attr(not(feature = "packed"), expect(unused_mut))] mut file: impl BufRead + Seek,
) -> Result<(u32, u32), PictureError> {
    use image::metadata::Orientation::*;
    #[cfg(feature = "packed")]
    {
        let bad = |e: std::io::Error| PictureError::new(e.to_string());
        let mut start = Vec::new();
        file.by_ref()
            .take(28)
            .read_to_end(&mut start)
            .map_err(bad)?;
        if crate::PackedPicture::is(&start) {
            return crate::PackedPicture::size(&start);
        }
        file.rewind().map_err(bad)?;
    }
    // Reading the size needs little memory in every format.
    let mut decoder = decoder(file, 64 * 1024 * 1024)?;
    let (width, height) = decoder.dimensions();
    Ok(match decoder.orientation().map_err(bad)? {
        Rotate90 | Rotate270 | Rotate90FlipH | Rotate270FlipH => (height, width),
        NoTransforms | Rotate180 | FlipHorizontal | FlipVertical => (width, height),
    })
}

fn decoder<'a>(
    file: impl BufRead + Seek + 'a,
    limit: u64,
) -> Result<impl ImageDecoder + 'a, PictureError> {
    let mut reader = ImageReader::new(file)
        .with_guessed_format()
        .map_err(|error| PictureError::new(error.to_string()))?;
    let format = reader
        .format()
        .and_then(|format| FORMATS.iter().find(|(known, ..)| *known == format));
    match format {
        None => return Err(PictureError::new("not a picture of a known kind")),
        Some((_, names, false)) => {
            let feature = names[0];
            return Err(PictureError::new(format!(
                "reading {} needs the feature `{feature}`",
                feature.to_uppercase()
            )));
        }
        Some(_) => {}
    }
    let mut limits = Limits::default();
    limits.max_alloc = Some(limit);
    reader.limits(limits);
    reader.into_decoder().map_err(bad)
}

fn bad(error: ImageError) -> PictureError {
    PictureError::new(error.to_string())
}
