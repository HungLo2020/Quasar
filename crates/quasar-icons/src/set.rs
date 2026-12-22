use resvg::{tiny_skia, usvg};
use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::sync::Arc;

/// The largest icon [`IconSet::render`] draws, in pixels.
pub const MAX_ICON_PIXELS: u32 = 1024;

/// A drawn icon: `size` by `size` pixels, straight-alpha RGBA, row by row
/// from the top.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Icon {
    pub size: u32,
    pub rgba: Vec<u8>,
}

/// An SVG that could not be read.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct IconError {
    pub name: String,
    pub reason: String,
}

impl fmt::Display for IconError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "icon \"{}\": {}", self.name, self.reason)
    }
}
impl std::error::Error for IconError {}

/// Icons by name, and the sizes drawn so far.
///
/// A drawn size is kept until [`IconSet::forget_drawn`], so asking again is a
/// lookup.
#[derive(Clone, Default)]
pub struct IconSet {
    icons: BTreeMap<String, Arc<usvg::Tree>>,
    drawn: HashMap<(String, u32), Arc<Icon>>,
}

impl IconSet {
    /// No icons at all.
    pub fn empty() -> Self {
        Self::default()
    }

    /// Quasar's own icons ([`crate::BUILTIN`]).
    pub fn builtin() -> Self {
        let mut set = Self::empty();
        for (name, svg) in crate::BUILTIN.iter().zip(crate::FILES) {
            // A test reads every file, so none can fail here.
            let read = set.add_svg(*name, svg.as_bytes());
            debug_assert!(read.is_ok(), "{read:?}");
        }
        set
    }

    /// Adds an SVG file's contents, or replaces the icon of that name.
    /// `currentColor` is drawn white, ready to be tinted; other colours stay
    /// as they are. Text and embedded pictures are left out: turn text into
    /// paths first.
    pub fn add_svg(&mut self, name: impl Into<String>, svg: &[u8]) -> Result<(), IconError> {
        let name = name.into();
        let options = usvg::Options {
            style_sheet: Some("svg { color: #ffffff }".into()),
            ..usvg::Options::default()
        };
        // By default an SVG may name any picture file on the computer.
        let nothing = usvg::Resolvers {
            image_href: usvg::ImageHrefResolver {
                resolve_data: Box::new(|_, _, _, _| None),
                resolve_string: Box::new(|_, _, _| None),
            },
        };
        let tree = usvg::Tree::from_data(svg, &options, &nothing).map_err(|error| IconError {
            name: name.clone(),
            reason: error.to_string(),
        })?;
        self.drawn.retain(|(drawn, _), _| *drawn != name);
        self.icons.insert(name, Arc::new(tree));
        Ok(())
    }

    pub fn contains(&self, name: &str) -> bool {
        self.icons.contains_key(name)
    }

    /// Every name, in order.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.icons.keys().map(String::as_str)
    }

    /// Draws `name` to fit a square of `pixels` physical pixels, centred if
    /// the icon is not square itself. `None` for an unknown name, or a size
    /// that is zero or over [`MAX_ICON_PIXELS`].
    ///
    /// Ask for the size it has on screen (logical size times the window's
    /// scale) rather than stretch one image: every size is drawn from the
    /// shapes, so it is sharp.
    pub fn render(&mut self, name: &str, pixels: u32) -> Option<Arc<Icon>> {
        if pixels == 0 || pixels > MAX_ICON_PIXELS {
            return None;
        }
        let key = (name.to_owned(), pixels);
        if let Some(icon) = self.drawn.get(&key) {
            return Some(icon.clone());
        }
        let tree = self.icons.get(name)?;
        let mut canvas = tiny_skia::Pixmap::new(pixels, pixels)?;
        let size = tree.size();
        let scale = pixels as f32 / size.width().max(size.height());
        let transform = tiny_skia::Transform::from_scale(scale, scale).post_translate(
            (pixels as f32 - size.width() * scale) * 0.5,
            (pixels as f32 - size.height() * scale) * 0.5,
        );
        resvg::render(tree, transform, &mut canvas.as_mut());
        let mut rgba = Vec::with_capacity(pixels as usize * pixels as usize * 4);
        for pixel in canvas.pixels() {
            let color = pixel.demultiply();
            rgba.extend([color.red(), color.green(), color.blue(), color.alpha()]);
        }
        let icon = Arc::new(Icon { size: pixels, rgba });
        self.drawn.insert(key, icon.clone());
        Some(icon)
    }

    /// Frees the drawn sizes, for example after the window moved to a screen
    /// with another scale.
    pub fn forget_drawn(&mut self) {
        self.drawn.clear();
    }
}

impl fmt::Debug for IconSet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("IconSet")
            .field("icons", &self.icons.len())
            .field("drawn", &self.drawn.len())
            .finish()
    }
}
