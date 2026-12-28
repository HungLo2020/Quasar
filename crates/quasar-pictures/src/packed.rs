//! Pictures that a graphics card reads without unpacking them.
use crate::{PictureError, Pixels};
use std::fmt;

/// How the pixels of a [`PackedPicture`] are stored. All but `Rgba8` are
/// blocks of 4 by 4 pixels.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum PackedFormat {
    /// Not packed, 4 bytes a pixel.
    Rgba8,
    /// Colors, and holes that are fully clear: half a byte a pixel.
    Bc1,
    /// Colors with smooth opacity: one byte a pixel.
    Bc3,
    /// One number, in red: half a byte a pixel.
    Bc4,
    /// Two numbers, in red and green: one byte a pixel. Bumps need no more,
    /// because the third follows from the two.
    Bc5,
    /// Colors with smooth opacity, much closer to the original than `Bc3`:
    /// one byte a pixel.
    Bc7,
}

impl PackedFormat {
    const ALL: [Self; 6] = [
        Self::Rgba8,
        Self::Bc1,
        Self::Bc3,
        Self::Bc4,
        Self::Bc5,
        Self::Bc7,
    ];

    /// The bytes of a block, or of a pixel of `Rgba8`.
    pub const fn block_bytes(self) -> usize {
        match self {
            Self::Rgba8 => 4,
            Self::Bc1 | Self::Bc4 => 8,
            Self::Bc3 | Self::Bc5 | Self::Bc7 => 16,
        }
    }

    /// The bytes of a picture without smaller copies.
    pub const fn bytes(self, width: u32, height: u32) -> usize {
        let (w, h) = match self {
            Self::Rgba8 => (width, height),
            _ => (width.div_ceil(4), height.div_ceil(4)),
        };
        (w as usize)
            .saturating_mul(h as usize)
            .saturating_mul(self.block_bytes())
    }

    /// Its numbers in Vulkan: for plain values and for colors as screens
    /// want them.
    const fn numbers(self) -> [u32; 2] {
        match self {
            Self::Rgba8 => [37, 43],
            // Those with holes.
            Self::Bc1 => [133, 134],
            Self::Bc3 => [137, 138],
            // Never colors.
            Self::Bc4 => [139, 139],
            Self::Bc5 => [141, 141],
            Self::Bc7 => [145, 146],
        }
    }

    /// The model of its colors in a KTX2 file, and what each part of a block
    /// holds: the first bit, the bits, and the channel.
    fn description(self) -> (u8, Vec<(u16, u8, u8)>) {
        match self {
            Self::Rgba8 => (1, vec![(0, 8, 0), (8, 8, 1), (16, 8, 2), (24, 8, 15)]),
            Self::Bc1 => (128, vec![(0, 64, 1)]),
            Self::Bc3 => (130, vec![(0, 64, 15), (64, 64, 0)]),
            Self::Bc4 => (131, vec![(0, 64, 0)]),
            Self::Bc5 => (132, vec![(0, 64, 0), (64, 64, 1)]),
            Self::Bc7 => (134, vec![(0, 128, 0)]),
        }
    }
}

/// A picture as a graphics card keeps it, with its smaller copies. Its file
/// is a [KTX2](https://www.khronos.org/ktx/) file, which other tools read
/// and write too.
#[derive(Clone, Eq, PartialEq)]
pub struct PackedPicture {
    width: u32,
    height: u32,
    format: PackedFormat,
    colors: bool,
    levels: Vec<Vec<u8>>,
}

impl fmt::Debug for PackedPicture {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PackedPicture")
            .field("width", &self.width)
            .field("height", &self.height)
            .field("format", &self.format)
            .field("levels", &self.levels.len())
            .finish_non_exhaustive()
    }
}

/// The side of a smaller copy.
const fn side(full: u32, level: u32) -> u32 {
    let side = match full.checked_shr(level) {
        Some(side) => side,
        None => 0,
    };
    if side == 0 { 1 } else { side }
}

const MAGIC: &[u8] = b"\xabKTX 20\xbb\r\n\x1a\n";
/// Where the sizes and places of the levels are, and the bytes of each.
const LEVELS: usize = 80;
const LEVEL: usize = 24;

impl PackedPicture {
    /// `levels` are the picture and its smaller copies, each half as wide and
    /// high as the one before. `colors` says that the values are colors as
    /// pictures have them (sRGB), not plain numbers; it is a note for other
    /// tools, and the bytes are the same.
    pub fn new(
        (width, height): (u32, u32),
        format: PackedFormat,
        colors: bool,
        levels: Vec<Vec<u8>>,
    ) -> Result<Self, PictureError> {
        if width == 0 || height == 0 {
            return Err(PictureError::new("the picture has no size"));
        }
        let most = width.max(height).ilog2() as usize + 1;
        if levels.is_empty() || levels.len() > most {
            return Err(PictureError::new(format!(
                "{width} by {height} pixels have 1 to {most} levels, not {}",
                levels.len()
            )));
        }
        for (n, level) in (0..).zip(&levels) {
            let needs = format.bytes(side(width, n), side(height, n));
            if level.len() != needs {
                return Err(PictureError::new(format!(
                    "level {n} has {} bytes instead of {needs}",
                    level.len()
                )));
            }
        }
        Ok(Self {
            width,
            height,
            format,
            colors,
            levels,
        })
    }

    pub fn width(&self) -> u32 {
        self.width
    }
    pub fn height(&self) -> u32 {
        self.height
    }
    pub fn format(&self) -> PackedFormat {
        self.format
    }
    /// Whether the values are colors, not plain numbers.
    pub fn is_colors(&self) -> bool {
        self.colors
    }
    /// The picture and its smaller copies.
    pub fn levels(&self) -> &[Vec<u8>] {
        &self.levels
    }
    /// The width and height of a level.
    pub fn level_size(&self, level: usize) -> (u32, u32) {
        let level = level as u32;
        (side(self.width, level), side(self.height, level))
    }
    /// The memory it takes on a graphics card that reads its format.
    pub fn bytes(&self) -> usize {
        self.levels.iter().map(Vec::len).sum()
    }

    /// Unpacks a level to RGBA, for a graphics card that can't read the
    /// format and for looking at the colors. A level that isn't there has no
    /// pixels.
    pub fn unpack(&self, level: usize) -> Pixels {
        let (width, height) = self.level_size(level);
        let Some(packed) = self.levels.get(level) else {
            let rgba = Vec::new();
            return Pixels {
                width: 0,
                height: 0,
                rgba,
            };
        };
        let rgba = match self.format {
            PackedFormat::Rgba8 => packed.to_vec(),
            format => unpack(format, packed, width as usize, height as usize),
        };
        Pixels {
            width,
            height,
            rgba,
        }
    }

    /// Whether a file starts like one that [`read`](Self::read) reads.
    pub fn is(file: &[u8]) -> bool {
        file.starts_with(MAGIC)
    }

    /// The width and height that the file has, from its start.
    pub fn size(file: &[u8]) -> Result<(u32, u32), PictureError> {
        let number = |at: usize| -> Option<u32> {
            Some(u32::from_le_bytes(file.get(at..at + 4)?.try_into().ok()?))
        };
        match (Self::is(file), number(20), number(24)) {
            (true, Some(width), Some(height)) if width > 0 && height > 0 => Ok((width, height)),
            _ => Err(PictureError::new("not a KTX2 picture")),
        }
    }

    /// Reads a KTX2 file with one flat picture in a [`PackedFormat`].
    /// `limit` is the most bytes that all levels may have.
    pub fn read(file: &[u8], limit: usize) -> Result<Self, PictureError> {
        let wrong = |what: &str| Err(PictureError::new(what));
        let Some(start) = file.get(..LEVELS).filter(|_| Self::is(file)) else {
            return wrong("not a KTX2 picture");
        };
        let number = |n: usize| {
            let bytes = start[12 + n * 4..].first_chunk().copied();
            u32::from_le_bytes(bytes.unwrap_or_default())
        };
        let [kind, _, width, height, depth] = [0, 1, 2, 3, 4].map(number);
        let [layers, faces, count, compressed] = [5, 6, 7, 8].map(number);
        if depth > 0 || layers > 1 || faces > 1 {
            return wrong("KTX2 files with several pictures can't be read");
        }
        if compressed != 0 {
            return wrong("KTX2 files that are compressed once more can't be read");
        }
        let kind = match kind {
            // The two without holes.
            131 => 133,
            132 => 134,
            kind => kind,
        };
        let known = PackedFormat::ALL
            .into_iter()
            .find(|f| f.numbers().contains(&kind));
        let Some(format) = known else {
            return Err(PictureError::new(format!(
                "KTX2 files in Vulkan's format {kind} can't be read"
            )));
        };
        let mut bytes = 0usize;
        let mut levels = Vec::new();
        // 0 asks the reader to make the smaller copies.
        for n in 0..count.max(1) as usize {
            let place = file.get(LEVELS + n * LEVEL..).and_then(|b| b.first_chunk());
            let place = place.and_then(|place: &[u8; 16]| {
                let [from, length] = [0, 8].map(|at| {
                    let bytes = place[at..].first_chunk().copied();
                    usize::try_from(u64::from_le_bytes(bytes.unwrap_or_default())).ok()
                });
                file.get(from?..from?.checked_add(length?)?)
            });
            let Some(level) = place else {
                return wrong("the KTX2 picture is cut off");
            };
            bytes = bytes.saturating_add(level.len());
            if bytes > limit {
                return Err(PictureError::new(format!(
                    "{width} by {height} pixels are more than the limit"
                )));
            }
            levels.push(level.to_vec());
        }
        let [plain, colors] = format.numbers();
        let colors = plain != colors && kind == colors;
        Self::new((width, height), format, colors, levels)
    }

    /// The KTX2 file of the picture. The same picture always gives the same
    /// bytes.
    pub fn write(&self) -> Vec<u8> {
        fn number(out: &mut Vec<u8>, value: u32) {
            out.extend(value.to_le_bytes());
        }
        let about = self.describe();
        let mut note = b"KTXwriter\0Quasar\0".to_vec();
        let mut notes = (note.len() as u32).to_le_bytes().to_vec();
        notes.append(&mut note);
        notes.resize(notes.len().next_multiple_of(4), 0);
        let count = self.levels.len();
        let about_at = LEVELS + count * LEVEL;
        let notes_at = about_at + about.len();
        // The smallest copy is first in the file, so that a part of it shows
        // something.
        let step = self.format.block_bytes();
        let mut end = notes_at + notes.len();
        let mut places = vec![0; count];
        for (place, level) in places.iter_mut().zip(&self.levels).rev() {
            *place = end.next_multiple_of(step);
            end = *place + level.len();
        }

        let mut out = Vec::with_capacity(end);
        out.extend(MAGIC);
        let kind = self.format.numbers()[usize::from(self.colors)];
        let (depth, layers, faces, compressed) = (0, 0, 1, 0);
        let start = [
            kind,
            1,
            self.width,
            self.height,
            depth,
            layers,
            faces,
            count as u32,
            compressed,
            about_at as u32,
            about.len() as u32,
            notes_at as u32,
            notes.len() as u32,
        ];
        start.into_iter().for_each(|v| number(&mut out, v));
        // No data that all levels share.
        out.extend([0; 16]);
        for (place, level) in places.iter().zip(&self.levels) {
            for value in [*place, level.len(), level.len()] {
                out.extend((value as u64).to_le_bytes());
            }
        }
        out.extend(about);
        out.extend(notes);
        for (place, level) in places.iter().zip(&self.levels).rev() {
            out.resize(*place, 0);
            out.extend(level);
        }
        out
    }

    /// The part of a KTX2 file that describes the pixels.
    fn describe(&self) -> Vec<u8> {
        let (model, samples) = self.format.description();
        let block = if self.format == PackedFormat::Rgba8 {
            0
        } else {
            3
        };
        let size = 24 + 16 * samples.len() as u32;
        let mut out = Vec::new();
        out.extend((size + 4).to_le_bytes());
        out.extend(0u32.to_le_bytes());
        out.extend((2 | size << 16).to_le_bytes());
        // The colors of usual screens, straight opacity.
        out.extend([model, 1, if self.colors { 2 } else { 1 }, 0]);
        out.extend([block, block, 0, 0]);
        out.extend([self.format.block_bytes() as u8, 0, 0, 0, 0, 0, 0, 0]);
        for (first, bits, channel) in samples {
            // Opacity is never bent like colors are.
            let plain = if channel == 15 && self.colors {
                0x10
            } else {
                0
            };
            out.extend(first.to_le_bytes());
            out.extend([bits - 1, channel | plain, 0, 0, 0, 0]);
            out.extend(0u32.to_le_bytes());
            let most = if bits == 8 { 255 } else { u32::MAX };
            out.extend(most.to_le_bytes());
        }
        out
    }
}

fn unpack(format: PackedFormat, packed: &[u8], width: usize, height: usize) -> Vec<u8> {
    let mut rgba = vec![0; width * height * 4];
    let across = width.div_ceil(4);
    // The most common format is slow to unpack, and rows don't share pixels.
    let rows = packed.chunks(across * format.block_bytes());
    let row = |(blocks, out): (&[u8], &mut [u8])| {
        for (x, block) in blocks.chunks_exact(format.block_bytes()).enumerate() {
            let pixels = unpack_block(format, block);
            let wide = (width - x * 4).min(4) * 4;
            for (line, from) in out.chunks_exact_mut(width * 4).zip(&pixels) {
                line[x * 16..][..wide].copy_from_slice(&from.as_flattened()[..wide]);
            }
        }
    };
    let work: Vec<_> = rows.zip(rgba.chunks_mut(width * 16)).collect();
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get());
    if packed.len() < 64 * 1024 || threads == 1 {
        work.into_iter().for_each(row);
        return rgba;
    }
    let share = work.len().div_ceil(threads);
    let mut work = work.into_iter();
    std::thread::scope(|scope| {
        loop {
            let part: Vec<_> = work.by_ref().take(share).collect();
            if part.is_empty() {
                break;
            }
            scope.spawn(move || part.into_iter().for_each(row));
        }
    });
    rgba
}

type Block = [[[u8; 4]; 4]; 4];

fn unpack_block(format: PackedFormat, block: &[u8]) -> Block {
    let mut out: Block = [[[0, 0, 0, 255]; 4]; 4];
    let mut few = [0; 32];
    match format {
        PackedFormat::Rgba8 => {}
        PackedFormat::Bc1 => bcdec_rs::bc1(block, out.as_flattened_mut().as_flattened_mut(), 16),
        PackedFormat::Bc3 => bcdec_rs::bc3(block, out.as_flattened_mut().as_flattened_mut(), 16),
        PackedFormat::Bc7 => bcdec_rs::bc7(block, out.as_flattened_mut().as_flattened_mut(), 16),
        PackedFormat::Bc4 => {
            bcdec_rs::bc4(block, &mut few, 4, false);
            for (pixel, v) in out.as_flattened_mut().iter_mut().zip(few) {
                *pixel = [v, 0, 0, 255];
            }
        }
        PackedFormat::Bc5 => {
            bcdec_rs::bc5(block, &mut few, 8, false);
            for (pixel, v) in out.as_flattened_mut().iter_mut().zip(few.chunks(2)) {
                *pixel = [v[0], v[1], 0, 255];
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(format: PackedFormat, colors: bool) -> PackedPicture {
        let levels = (0..4)
            .map(|n| vec![n as u8 * 7 + 1; format.bytes(side(13, n), side(6, n))])
            .collect();
        PackedPicture::new((13, 6), format, colors, levels).unwrap()
    }

    #[test]
    fn a_file_gives_back_the_picture() {
        for format in PackedFormat::ALL {
            for colors in [false, true] {
                let colors = colors && format.numbers()[0] != format.numbers()[1];
                let packed = picture(format, colors);
                let file = packed.write();
                assert!(PackedPicture::is(&file));
                assert_eq!(PackedPicture::size(&file).unwrap(), (13, 6));
                assert_eq!(PackedPicture::read(&file, 1 << 20).unwrap(), packed);
                assert_eq!(packed.write(), file);
                let read = ktx2::Reader::new(&file).unwrap();
                assert!(read.writer().unwrap().starts_with("Quasar"));
                assert!(read.basic_dfd().is_some());
            }
        }
    }

    #[test]
    fn damaged_files_are_errors() {
        let file = picture(PackedFormat::Bc7, true).write();
        for length in 0..file.len() {
            assert!(PackedPicture::read(&file[..length], 1 << 20).is_err());
        }
        // No byte of the start makes it panic.
        for at in 0..200 {
            for value in [0, 1, 0x7f, 0xff] {
                let mut file = file.clone();
                file[at] = value;
                if let Ok(read) = PackedPicture::read(&file, 1 << 20) {
                    read.unpack(0);
                }
            }
        }
        assert!(PackedPicture::read(&file, 32).is_err());
        let few = vec![vec![0; 16]];
        assert!(PackedPicture::new((8, 8), PackedFormat::Bc7, true, few).is_err());
    }

    #[test]
    fn blocks_become_pixels_also_at_uneven_edges() {
        // One value everywhere: 200, and 40 in green.
        let one = |v: u8| [v, v, 0, 0, 0, 0, 0, 0];
        let block = [one(200), one(40)].concat();
        let levels = vec![block.repeat(4), block.repeat(2), block.clone()];
        let packed = PackedPicture::new((7, 5), PackedFormat::Bc5, false, levels);
        let error = packed.unwrap_err().to_string();
        assert!(
            error.contains("level 1 has 32 bytes instead of 16"),
            "{error}"
        );
        let levels = vec![block.repeat(4), block.clone(), block];
        let packed = PackedPicture::new((7, 5), PackedFormat::Bc5, false, levels).unwrap();
        for (level, size) in [(0, (7, 5)), (1, (3, 2)), (2, (1, 1))] {
            let pixels = packed.unpack(level);
            assert_eq!((pixels.width, pixels.height), size);
            assert_eq!(pixels.rgba.len(), (size.0 * size.1 * 4) as usize);
            assert!(pixels.rgba.chunks(4).all(|p| p == [200, 40, 0, 255]));
        }
        assert_eq!(packed.unpack(3).rgba, []);
    }
}
