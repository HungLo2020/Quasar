use crate::{Result, invalid};
use std::{
    collections::BTreeMap,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};
static NEXT: AtomicU64 = AtomicU64::new(2);
/// Source of [`Textures::revision`] values.
static REVISION: AtomicU64 = AtomicU64::new(1);
fn next_revision() -> u64 {
    REVISION.fetch_add(1, Ordering::Relaxed)
}
/// Opaque, non-reused texture identity. Builtins are available in every store.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TextureId(pub(crate) u64);
impl TextureId {
    pub const WHITE: Self = Self(0);
    pub const FONT: Self = Self(1);
}
#[derive(Debug, Clone)]
pub struct Image {
    pub(crate) width: u32,
    pub(crate) height: u32,
    /// A `Vec` inside, so that decoded pixels come and go without a copy.
    pub(crate) rgba: Arc<Vec<u8>>,
}
impl Image {
    /// A picture of RGBA8 pixels. A `Vec` is taken as it is, without a copy.
    pub fn new(width: u32, height: u32, rgba: impl Into<Vec<u8>>) -> Result<Self> {
        let rgba = rgba.into();
        if width == 0
            || height == 0
            || width > 16384
            || height > 16384
            || rgba.len() as u64 != u64::from(width) * u64::from(height) * 4
        {
            return Err(invalid("invalid RGBA image dimensions or byte count"));
        }
        Ok(Self {
            width,
            height,
            rgba: Arc::new(rgba),
        })
    }
    pub fn width(&self) -> u32 {
        self.width
    }
    pub fn height(&self) -> u32 {
        self.height
    }
    pub fn rgba(&self) -> &[u8] {
        &self.rgba
    }
    /// The pixels, to change or to keep. Without a copy, unless there is a
    /// clone of this image.
    pub fn into_rgba(self) -> Vec<u8> {
        Arc::unwrap_or_clone(self.rgba)
    }
}
/// A single-channel image: one byte per texel, how much of the texel is
/// covered (a font atlas, a soft mask). It draws as white with the byte as
/// alpha, so the quad's tint gives the colour, at a quarter of the memory of
/// the same mask as RGBA. Bound with a palette, the bytes are the indices.
#[derive(Debug, Clone)]
pub struct CoverageImage {
    width: u32,
    height: u32,
    coverage: Arc<[u8]>,
}
impl CoverageImage {
    pub fn new(width: u32, height: u32, coverage: impl Into<Arc<[u8]>>) -> Result<Self> {
        let coverage = coverage.into();
        if width == 0
            || height == 0
            || width > 16384
            || height > 16384
            || coverage.len() as u64 != u64::from(width) * u64::from(height)
        {
            return Err(invalid("invalid coverage image dimensions or byte count"));
        }
        Ok(Self {
            width,
            height,
            coverage,
        })
    }
    pub fn width(&self) -> u32 {
        self.width
    }
    pub fn height(&self) -> u32 {
        self.height
    }
    pub fn coverage(&self) -> &[u8] {
        &self.coverage
    }
}
/// CPU texels of either kind of image.
#[derive(Clone, Copy)]
pub(crate) struct Texels<'a> {
    pub width: u32,
    pub height: u32,
    /// Bytes per texel: 4 (RGBA) or 1 (coverage).
    pub bytes: u32,
    pub data: &'a [u8],
}
#[derive(Clone, Copy, Debug)]
struct External {
    size: (u32, u32),
    coverage: bool,
}
/// Immutable image assets; GPU renderers cache uploads by identity, not per frame.
/// Removing an asset invalidates future draw lists referencing it.
#[derive(Clone, Debug)]
pub struct Textures {
    pub(crate) images: BTreeMap<TextureId, Image>,
    coverage: BTreeMap<TextureId, CoverageImage>,
    external: BTreeMap<TextureId, External>,
    /// Unique to this content: changes with every insertion and removal.
    revision: u64,
}
impl Default for Textures {
    fn default() -> Self {
        Self {
            external: BTreeMap::new(),
            coverage: BTreeMap::new(),
            revision: next_revision(),
            images: BTreeMap::from([
                (TextureId::WHITE, Image::new(1, 1, vec![255; 4]).unwrap()),
                (TextureId::FONT, crate::font::atlas()),
            ]),
        }
    }
}
impl Textures {
    pub fn insert(&mut self, image: Image) -> TextureId {
        let id = TextureId(NEXT.fetch_add(1, Ordering::Relaxed));
        self.images.insert(id, image);
        self.revision = next_revision();
        id
    }
    /// Adds a single-channel image ([`CoverageImage`]).
    pub fn insert_coverage(&mut self, image: CoverageImage) -> TextureId {
        let id = TextureId(NEXT.fetch_add(1, Ordering::Relaxed));
        self.coverage.insert(id, image);
        self.revision = next_revision();
        id
    }
    /// Declares GPU-only image metadata. A GPU renderer must register the image.
    pub fn declare_external(&mut self, width: u32, height: u32) -> Result<TextureId> {
        self.declare(width, height, false)
    }
    pub(crate) fn declare(&mut self, width: u32, height: u32, coverage: bool) -> Result<TextureId> {
        if width == 0 || height == 0 || width > 16384 || height > 16384 {
            return Err(invalid("invalid external image dimensions"));
        }
        let id = TextureId(NEXT.fetch_add(1, Ordering::Relaxed));
        let size = (width, height);
        self.external.insert(id, External { size, coverage });
        self.revision = next_revision();
        Ok(id)
    }
    pub fn dimensions(&self, id: TextureId) -> Option<(u32, u32)> {
        self.images
            .get(&id)
            .map(|i| (i.width, i.height))
            .or_else(|| self.external.get(&id).map(|e| e.size))
            .or_else(|| self.coverage.get(&id).map(|i| (i.width, i.height)))
    }
    /// Whether `id` is a single-channel coverage texture: a
    /// [`CoverageImage`], or a view registered as one.
    pub fn is_coverage(&self, id: TextureId) -> bool {
        self.coverage.contains_key(&id) || self.external.get(&id).is_some_and(|e| e.coverage)
    }
    pub fn get_coverage(&self, id: TextureId) -> Option<&CoverageImage> {
        self.coverage.get(&id)
    }
    /// Texels of an RGBA or coverage image held here.
    pub(crate) fn texels(&self, id: TextureId) -> Option<Texels<'_>> {
        let rgba = self.images.get(&id).map(|i| Texels {
            width: i.width,
            height: i.height,
            bytes: 4,
            data: &i.rgba,
        });
        rgba.or_else(|| {
            self.coverage.get(&id).map(|i| Texels {
                width: i.width,
                height: i.height,
                bytes: 1,
                data: &i.coverage,
            })
        })
    }
    #[cfg(feature = "gpu")]
    pub(crate) fn revision(&self) -> u64 {
        self.revision
    }
    pub fn get(&self, id: TextureId) -> Option<&Image> {
        self.images.get(&id)
    }
    pub fn remove(&mut self, id: TextureId) -> bool {
        if id.0 < 2 {
            false
        } else {
            let removed = self.images.remove(&id).is_some()
                | self.external.remove(&id).is_some()
                | self.coverage.remove(&id).is_some();
            if removed {
                self.revision = next_revision();
            }
            removed
        }
    }
}

/// How [`Image::decode_png_with`] reads a file.
#[cfg(feature = "png")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PngOptions {
    /// Whether to read files with wrong checksums, which some programs write.
    /// A damaged picture may then load with wrong pixels. Off by default.
    pub ignore_checksums: bool,
    /// How large the picture may be in memory, with 4 bytes a pixel. A file of
    /// a few kilobytes can ask for all of it. The default is 64 MiB, which is
    /// 4096 x 4096. No side can be over 16384, which is the most that graphics
    /// cards commonly take.
    pub max_bytes: usize,
}
#[cfg(feature = "png")]
impl Default for PngOptions {
    fn default() -> Self {
        Self {
            ignore_checksums: false,
            max_bytes: 64 * 1024 * 1024,
        }
    }
}

#[cfg(feature = "png")]
impl Image {
    /// Decodes a picture: a PNG and, with the feature `pictures`, whatever
    /// `quasar-pictures` reads. Limited like [`decode_png`](Self::decode_png).
    pub fn decode(bytes: &[u8]) -> Result<Self> {
        #[cfg(feature = "pictures")]
        if !bytes.starts_with(b"\x89PNG") {
            let picture = quasar_pictures::decode(bytes, 64 * 1024 * 1024)
                .map_err(|e| invalid(e.to_string()))?;
            return Self::new(picture.width, picture.height, picture.rgba);
        }
        Self::decode_png(bytes)
    }
    /// [`decode`](Self::decode) for a file.
    pub fn load(path: impl AsRef<std::path::Path>) -> Result<Self> {
        let named =
            |e: &dyn std::fmt::Display| invalid(format!("{}: {e}", path.as_ref().display()));
        let bytes = std::fs::read(path.as_ref()).map_err(|e| named(&e))?;
        Self::decode(&bytes).map_err(|e| named(&e))
    }
    /// Bounded CPU decode of PNG RGB/RGBA/grayscale/indexed images to RGBA8.
    /// No graphics device is required. Of an animated PNG it is the still
    /// picture that programs without animations show. Limits are those of
    /// [`PngOptions::default`].
    pub fn decode_png(reader: impl std::io::Read) -> Result<Self> {
        Self::decode_png_with(reader, PngOptions::default())
    }
    /// [`decode_png`](Self::decode_png) for files that need something else,
    /// such as those of players.
    ///
    /// ```
    /// # use quasar_render_2d::{Image, PngOptions, encode_png};
    /// # let file = encode_png(1, 1, &[255; 4])?;
    /// let options = PngOptions {
    ///     ignore_checksums: true,
    ///     max_bytes: 256 * 1024 * 1024,
    /// };
    /// let image = Image::decode_png_with(&file[..], options)?;
    /// # assert_eq!(image.rgba(), [255; 4]);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn decode_png_with(reader: impl std::io::Read, options: PngOptions) -> Result<Self> {
        let mut decoder = png::Decoder::new(reader);
        decoder.ignore_checksums(options.ignore_checksums);
        decoder.set_limits(png::Limits {
            bytes: 64 * 1024 * 1024,
        });
        decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
        let mut reader = decoder
            .read_info()
            .map_err(|e| invalid(format!("PNG header: {e}")))?;
        let info = reader.info();
        let bytes = u64::from(info.width) * u64::from(info.height) * 4;
        if info.width == 0
            || info.height == 0
            || info.width > 16384
            || info.height > 16384
            || bytes > options.max_bytes as u64
        {
            return Err(invalid(format!(
                "a PNG of {}x{} is over the limit of 16384 a side or {} bytes decoded",
                info.width, info.height, options.max_bytes
            )));
        }
        let mut buffer = vec![0; reader.output_buffer_size()];
        let frame = reader
            .next_frame(&mut buffer)
            .map_err(|e| invalid(format!("PNG pixels: {e}")))?;
        let source = &buffer[..frame.buffer_size()];
        let rgba = match frame.color_type {
            png::ColorType::Rgba => {
                buffer.truncate(frame.buffer_size());
                buffer
            }
            png::ColorType::Rgb => source
                .as_chunks::<3>()
                .0
                .iter()
                .flat_map(|p| [p[0], p[1], p[2], 255])
                .collect(),
            png::ColorType::Grayscale => source.iter().flat_map(|v| [*v, *v, *v, 255]).collect(),
            png::ColorType::GrayscaleAlpha => source
                .as_chunks::<2>()
                .0
                .iter()
                .flat_map(|p| [p[0], p[0], p[0], p[1]])
                .collect(),
            png::ColorType::Indexed => return Err(invalid("PNG palette was not expanded")),
        };
        Self::new(frame.width, frame.height, rgba)
    }
    pub fn load_png(path: impl AsRef<std::path::Path>) -> Result<Self> {
        let file = std::fs::File::open(path.as_ref())
            .map_err(|e| invalid(format!("{}: {e}", path.as_ref().display())))?;
        Self::decode_png(std::io::BufReader::new(file))
    }
}

/// Saves tightly packed, top-to-bottom RGBA8 pixels without a graphics device.
/// [`encode_png`] into a file.
#[cfg(feature = "png")]
pub fn write_png(
    path: impl AsRef<std::path::Path>,
    width: u32,
    height: u32,
    rgba: &[u8],
) -> Result<()> {
    let bytes = encode_png(width, height, rgba)?;
    std::fs::write(path.as_ref(), bytes)
        .map_err(|e| invalid(format!("{}: {e}", path.as_ref().display())))
}

/// The bytes of a PNG file of tightly packed, top-to-bottom RGBA8 pixels, for
/// what is sent or stored elsewhere. Needs no graphics device.
#[cfg(feature = "png")]
pub fn encode_png(width: u32, height: u32, rgba: &[u8]) -> Result<Vec<u8>> {
    if width == 0 || height == 0 || width > 16384 || height > 16384 {
        return Err(invalid("PNG dimensions must be 1..16384"));
    }
    let expected = u64::from(width) * u64::from(height) * 4;
    if rgba.len() as u64 != expected {
        return Err(invalid("RGBA length does not match PNG dimensions"));
    }
    let mut bytes = Vec::new();
    let mut encoder = png::Encoder::new(&mut bytes, width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder
        .write_header()
        .and_then(|mut writer| {
            writer.write_image_data(rgba)?;
            writer.finish()
        })
        .map_err(|e| invalid(format!("PNG write: {e}")))?;
    Ok(bytes)
}

#[cfg(feature = "assets")]
impl quasar_assets::Asset for Image {
    fn memory_size(&self) -> usize {
        self.rgba.len()
    }
}
/// [`Image::decode`] through the existing mounted asset service/cache.
#[cfg(feature = "assets")]
#[derive(Debug, Default, Clone, Copy)]
pub struct ImageLoader;
#[cfg(feature = "assets")]
impl quasar_assets::AssetLoader for ImageLoader {
    type Asset = Image;
    fn max_source_bytes(&self) -> usize {
        64 * 1024 * 1024
    }
    fn load(
        &self,
        context: &quasar_assets::LoadContext<'_>,
    ) -> std::result::Result<Image, quasar_assets::AssetError> {
        Image::decode(context.bytes()).map_err(|e| {
            quasar_assets::AssetError::new(quasar_assets::AssetErrorKind::Loader, e.to_string())
        })
    }
}
