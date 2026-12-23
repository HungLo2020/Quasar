//! Pictures of the asset files, on their way to the GPU.
use quasar_assets::{AssetCache, AssetFiles, ReadAhead};
use quasar_frame::{Gpu, GraphicsResult};
use quasar_render_graph::pipeline::{Picture, decode_picture};
use std::ops::Deref;

/// Pictures that a scene on its way will need.
static AHEAD: ReadAhead<Picture> = ReadAhead::new(256);

/// The endings of what [`read_picture`] reads.
pub(super) const PICTURES: &[&str] = if cfg!(feature = "pictures") {
    &["png", "jpg", "jpeg", "webp", "gif", "bmp"]
} else {
    &["png"]
};

fn read(files: &AssetFiles, path: &str) -> Result<Picture, String> {
    let bytes = files.read(path).map_err(|e| e.message().to_owned())?;
    decode_picture(&bytes)
}

/// Reads a picture that [`read_picture`] will be asked for.
pub(super) fn read_picture_ahead(files: &AssetFiles, path: &str) {
    AHEAD.read(files, path, |files, path| read(files, path).ok());
}

/// Reads a picture as RGBA8.
pub(super) fn read_picture(files: &AssetFiles, path: &str) -> Result<Picture, String> {
    match AHEAD.take(files, path) {
        Some(picture) => Ok(picture),
        None => read(files, path),
    }
}

/// A texture on the GPU.
pub(super) struct Image {
    _texture: vulkanic_gal::Texture,
    pub view: vulkanic_gal::TextureView,
    pub size: (u32, u32),
}

impl Image {
    pub fn new(gpu: &Gpu, label: &str, size: (u32, u32), rgba: &[u8]) -> GraphicsResult<Self> {
        let (texture, view) = quasar_frame::rgba8_texture(gpu, label, size.0, size.1, rgba)?;
        Ok(Self {
            _texture: texture,
            view,
            size,
        })
    }
}

/// What went wrong with files. Each problem is printed once.
#[derive(Default)]
pub(super) struct Problems(Vec<String>);

impl Problems {
    /// Notes how it went with `path`, in place of what was wrong with it.
    pub fn note<T>(&mut self, path: &str, result: &Result<T, String>) {
        let own = format!("{path}: ");
        let problem = result.as_ref().err().map(|e| own.clone() + e);
        let known = problem.as_ref().is_some_and(|p| self.0.contains(p));
        self.0.retain(|p| !p.starts_with(&own));
        match problem {
            Some(problem) if known => self.0.push(problem),
            Some(problem) => self.add(problem),
            None => {}
        }
    }

    /// Adds one that is not about a file.
    pub fn add(&mut self, problem: String) {
        if !self.0.contains(&problem) {
            eprintln!("standard renderer: {problem}");
            self.0.push(problem);
        }
    }

    pub fn retain(&mut self, keep: impl FnMut(&String) -> bool) {
        self.0.retain(keep);
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }
}

impl Deref for Problems {
    type Target = [String];
    fn deref(&self) -> &[String] {
        &self.0
    }
}

/// Pictures read from the asset files the first time they are drawn.
pub(super) struct Pictures {
    files: AssetFiles,
    /// The sharp ones and the smoothed ones.
    pictures: [AssetCache<Image>; 2],
    pub problems: Problems,
}

impl Pictures {
    pub fn new(files: AssetFiles) -> Self {
        Self {
            files,
            pictures: [AssetCache::lasting(), AssetCache::lasting()],
            problems: Problems::default(),
        }
    }

    /// Reads a picture unless it was. One that failed is tried again once
    /// its file changes.
    pub fn need(&mut self, gpu: &Gpu, path: &str, smooth: bool) {
        let pictures = &mut self.pictures[usize::from(smooth)];
        let found = pictures.get(&self.files, path, |files, path| {
            let (w, h, rgba) = read_picture(files, path)?;
            Image::new(gpu, path, (w, h), &rgba).map_err(|e| e.to_string())
        });
        if found.is_new {
            self.problems.note(path, found.content);
        }
    }

    pub fn get(&self, path: &str, smooth: bool) -> Option<&Image> {
        self.pictures[usize::from(smooth)].peek(path)
    }

    /// The views of the sharp ones.
    pub fn sharp(&self) -> impl Iterator<Item = &vulkanic_gal::TextureView> {
        let all = self.pictures[0].iter();
        all.filter_map(|(_, picture)| Some(&picture.as_ref().ok()?.view))
    }

    pub fn clear(&mut self) {
        self.pictures.iter_mut().for_each(AssetCache::clear);
    }
}
