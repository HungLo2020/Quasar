//! Pictures of the asset files, on their way to the GPU.
use super::cameras;
use quasar_assets::model::{ModelImage, ModelPixels};
use quasar_assets::{AssetCache, AssetFiles, ReadAhead};
use quasar_frame::{Gpu, GraphicsResult};
use quasar_pictures::PackedPicture;
use quasar_render_graph::pipeline::{Picture, decode_picture};
use std::ops::Deref;

/// Pictures that a scene on its way will need.
static AHEAD: ReadAhead<ModelImage> = ReadAhead::new(256);

/// The most memory that a packed picture may take.
const MOST: usize = 1024 * 1024 * 1024;

/// The endings of what [`read_picture`] reads.
pub(super) const PICTURES: &[&str] = if cfg!(feature = "pictures") {
    &["png", "jpg", "jpeg", "webp", "gif", "bmp", "ktx2"]
} else {
    &["png", "ktx2"]
};

fn read(files: &AssetFiles, path: &str) -> Result<ModelImage, String> {
    let bytes = files.read(path).map_err(|e| e.message().to_owned())?;
    if PackedPicture::is(&bytes) {
        let packed = PackedPicture::read(&bytes, MOST).map_err(|e| e.to_string())?;
        return Ok(packed.into());
    }
    let (width, height, rgba) = decode_picture(&bytes)?;
    Ok(ModelImage::new(width, height, rgba))
}

/// Reads a picture that [`read_picture`] will be asked for.
pub(super) fn read_picture_ahead(files: &AssetFiles, path: &str) {
    AHEAD.read(files, path, |files, path| read(files, path).ok());
}

/// Reads a picture as it is, packed or not.
pub(super) fn read_image(files: &AssetFiles, path: &str) -> Result<ModelImage, String> {
    match AHEAD.take(files, path) {
        Some(picture) => Ok(picture),
        None => read(files, path),
    }
}

/// Reads a picture as RGBA8.
pub(super) fn read_picture(files: &AssetFiles, path: &str) -> Result<Picture, String> {
    let image = read_image(files, path)?;
    let rgba = match image.pixels {
        ModelPixels::Rgba(rgba) => rgba,
        ModelPixels::Packed(packed) => packed.unpack(0).rgba,
    };
    Ok((image.width, image.height, rgba))
}

/// A texture on the GPU.
#[derive(Clone)]
pub(super) struct Image {
    pub texture: vulkanic_gal::Texture,
    pub view: vulkanic_gal::TextureView,
    pub size: (u32, u32),
}

impl Image {
    pub fn new(gpu: &Gpu, label: &str, size: (u32, u32), rgba: &[u8]) -> GraphicsResult<Self> {
        let (texture, view) = quasar_frame::rgba8_texture(gpu, label, size.0, size.1, rgba)?;
        Ok(Self {
            texture,
            view,
            size,
        })
    }

    pub fn of(texture: vulkanic_gal::Texture) -> Self {
        Self {
            view: texture.create_view(&Default::default()),
            size: (texture.width(), texture.height()),
            texture,
        }
    }
}

/// How long a problem is listed.
#[derive(Clone, Copy, PartialEq)]
enum Listed {
    /// Until it is cleared.
    Always,
    /// It was there since the last [`Problems::sweep`].
    Now,
    /// It was there before.
    Before,
}

/// What went wrong. Each problem is printed once while it is listed.
#[derive(Default)]
pub(super) struct Problems {
    texts: Vec<String>,
    /// For each of `texts`.
    listed: Vec<Listed>,
}

impl Problems {
    /// Notes how it went with `path`, in place of what was wrong with it.
    pub fn note<T>(&mut self, path: &str, result: &Result<T, String>) {
        let own = format!("{path}: ");
        let problem = result.as_ref().err().map(|e| own.clone() + e);
        self.retain(|p| !p.starts_with(&own) || problem.as_deref() == Some(p));
        if let Some(problem) = problem {
            self.keep(&problem);
        }
    }

    /// Lists one until [`Self::sweep`] is called twice without it.
    pub fn keep(&mut self, problem: &str) {
        self.list(problem, Listed::Now);
    }

    /// Lists one until it is cleared.
    pub fn add(&mut self, problem: String) {
        self.list(&problem, Listed::Always);
    }

    fn list(&mut self, problem: &str, how: Listed) {
        if let Some(i) = self.texts.iter().position(|p| p == problem) {
            self.listed[i] = how;
            return;
        }
        eprintln!("standard renderer: {problem}");
        self.texts.push(problem.to_owned());
        self.listed.push(how);
    }

    /// Once a frame, before its problems: forgets those that the last frame
    /// didn't have any more.
    pub fn sweep(&mut self) {
        let mut listed = std::mem::take(&mut self.listed);
        let mut each = listed.iter();
        self.texts.retain(|_| each.next() != Some(&Listed::Before));
        listed.retain_mut(|l| {
            let stays = *l != Listed::Before;
            if *l == Listed::Now {
                *l = Listed::Before;
            }
            stays
        });
        self.listed = listed;
    }

    pub fn retain(&mut self, mut keep: impl FnMut(&str) -> bool) {
        let mut texts = self.texts.iter();
        self.listed
            .retain(|_| texts.next().is_some_and(|p| keep(p)));
        self.texts.retain(|p| keep(p));
    }

    pub fn clear(&mut self) {
        self.texts.clear();
        self.listed.clear();
    }
}

impl Deref for Problems {
    type Target = [String];
    fn deref(&self) -> &[String] {
        &self.texts
    }
}

/// Pictures read from the asset files the first time they are drawn.
pub(super) struct Pictures {
    files: AssetFiles,
    /// The sharp ones and the smoothed ones.
    pictures: [AssetCache<Image>; 2],
    /// Those that cameras draw.
    pub cameras: cameras::Shown,
    pub problems: Problems,
}

impl Pictures {
    pub fn new(files: AssetFiles) -> Self {
        Self {
            files,
            pictures: [AssetCache::lasting(), AssetCache::lasting()],
            cameras: Default::default(),
            problems: Problems::default(),
        }
    }

    /// Reads a picture unless it was, and returns whether it is new. One that
    /// failed is tried again once its file changes.
    pub fn need(&mut self, gpu: &Gpu, path: &str, smooth: bool) -> bool {
        if let Some(name) = cameras::name_of(path) {
            if !self.cameras.contains_key(name) {
                self.problems.keep(&cameras::missing(path));
            }
            // Its samplers may have to be set again.
            return true;
        }
        let pictures = &mut self.pictures[usize::from(smooth)];
        let found = pictures.get(&self.files, path, |files, path| {
            let (w, h, rgba) = read_picture(files, path)?;
            Image::new(gpu, path, (w, h), &rgba).map_err(|e| e.to_string())
        });
        if found.is_new || found.content.is_err() {
            self.problems.note(path, found.content);
        }
        found.is_new
    }

    pub fn get(&self, path: &str, smooth: bool) -> Option<&Image> {
        if let Some(name) = cameras::name_of(path) {
            return self.cameras.get(name);
        }
        self.pictures[usize::from(smooth)].peek(path)
    }

    pub fn clear(&mut self) {
        self.pictures.iter_mut().for_each(AssetCache::clear);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn problems_go_when_what_had_them_does() {
        let mut problems = Problems::default();
        problems.add("no font".into());
        let missing = Err::<(), _>("not found".to_owned());
        for _ in 0..3 {
            problems.sweep();
            problems.note("a.png", &missing);
        }
        assert_eq!(*problems, ["no font", "a.png: not found"]);
        // Nothing shows a.png any more.
        problems.sweep();
        problems.sweep();
        assert_eq!(*problems, ["no font"]);
        // It is there again, and then it loads.
        problems.note("a.png", &missing);
        assert_eq!(problems.len(), 2);
        problems.note("a.png", &Ok(()));
        assert_eq!(*problems, ["no font"]);
    }
}
