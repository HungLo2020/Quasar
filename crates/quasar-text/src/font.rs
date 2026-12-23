use crate::layout::{LayoutStats, SharedLayout, TextLayout};
use crate::style::TextStyle;
use crate::{TextError, TextResult};
use cosmic_text::Fallback;
use cosmic_text::FontSystem;
use cosmic_text::fontdb;
use cosmic_text::fontdb::{Database, Source};
use std::collections::{HashMap, VecDeque};
use std::hash::{BuildHasher, RandomState};
use std::path::Path;
use std::sync::Arc;
use unicode_script::Script;

/// One font file registered with a [`FontStack`].
#[derive(Clone, Debug)]
pub struct FontData {
    /// Human-readable source name, usually the file name.
    pub name: String,
    pub bytes: Arc<[u8]>,
    /// Optional license identifier or notice shipped by the caller.
    pub license: Option<String>,
}

impl FontData {
    pub fn new(name: impl Into<String>, bytes: impl Into<Arc<[u8]>>) -> Self {
        Self {
            name: name.into(),
            bytes: bytes.into(),
            license: None,
        }
    }

    pub fn with_license(mut self, license: impl Into<String>) -> Self {
        self.license = Some(license.into());
        self
    }
}

/// A deterministic, caller-owned collection of font files.
///
/// `FontStack` never scans system fonts by itself. This keeps shaping, fallback
/// and tests independent of the host. Feature `system-fonts` adds
/// `with_system_fonts` for programs that want them. Call
/// [`FontStack::add_path`] to load fonts from disk, or register already-owned
/// bytes with [`FontStack::add_font`].
#[derive(Clone, Debug, Default)]
pub struct FontStack {
    pub(crate) fonts: Vec<FontData>,
    pub(crate) default_family: Option<String>,
    pub(crate) default_monospace: Option<String>,
    #[cfg(feature = "system-fonts")]
    pub(crate) system: Option<crate::SystemFonts>,
}

impl FontStack {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add_font(&mut self, font: FontData) -> &mut Self {
        self.fonts.push(font);
        self
    }

    pub fn add_bytes(&mut self, name: impl Into<String>, bytes: impl Into<Arc<[u8]>>) -> &mut Self {
        self.fonts.push(FontData::new(name, bytes));
        self
    }

    pub fn add_path(&mut self, path: impl AsRef<Path>) -> TextResult<&mut Self> {
        let path = path.as_ref();
        let bytes = std::fs::read(path)
            .map_err(|error| TextError::Io(format!("{}: {error}", path.display())))?;
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("font");
        self.fonts.push(FontData::new(name, bytes));
        Ok(self)
    }

    /// Sets the family used for `Family::SansSerif` and as the UI default.
    pub fn with_default_family(&mut self, family: impl Into<String>) -> &mut Self {
        self.default_family = Some(family.into());
        self
    }

    pub fn with_default_monospace(&mut self, family: impl Into<String>) -> &mut Self {
        self.default_monospace = Some(family.into());
        self
    }

    pub fn is_empty(&self) -> bool {
        self.fonts.is_empty()
    }

    pub fn len(&self) -> usize {
        self.fonts.len()
    }

    /// Builds a shaping engine with the given locale for font fallback and
    /// language-sensitive shaping.
    pub fn build(&self, locale: impl Into<String>) -> TextResult<TextEngine> {
        TextEngine::from_stack(self, locale.into())
    }
}

/// Metadata for one registered face.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FontFace {
    pub family: String,
    pub post_script_name: String,
    pub weight: u16,
    pub italic: bool,
    pub monospaced: bool,
}

/// Font loading, shaping and cached text layout.
///
/// The engine owns a private `fontdb` database. The registered [`FontStack`] is
/// the complete fallback universe.
pub struct TextEngine {
    font_system: FontSystem,
    faces: Vec<FontFace>,
    default_family: String,
    locale: String,
    /// By the hash of text, style and width, so that looking one up needs no
    /// copies of them.
    layouts: HashMap<u64, Vec<(Option<u32>, SharedLayout)>>,
    /// The hashes, those laid out first in front.
    layout_order: VecDeque<u64>,
    hasher: RandomState,
    layout_capacity: usize,
    stats: LayoutStats,
}

impl std::fmt::Debug for TextEngine {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("TextEngine")
            .field("faces", &self.faces)
            .field("default_family", &self.default_family)
            .field("locale", &self.locale)
            .field("stats", &self.stats)
            .finish_non_exhaustive()
    }
}

fn check(style: &TextStyle, width: Option<f32>) -> TextResult<()> {
    style.validate()?;
    match width {
        Some(width) if !width.is_finite() || width < 0.0 => Err(TextError::InvalidLayout(format!(
            "layout width must be finite and non-negative, got {width}"
        ))),
        _ => Ok(()),
    }
}

impl TextEngine {
    pub fn from_stack(stack: &FontStack, locale: String) -> TextResult<Self> {
        let mut db = Database::new();
        for font in &stack.fonts {
            let source: Source = Source::Binary(Arc::new(FontBytes(font.bytes.clone())));
            let ids = db.load_font_source(source);
            if ids.is_empty() {
                return Err(TextError::InvalidFont(font.name.clone()));
            }
        }
        // Fallback walks the caller's own fonts first, whatever else is there.
        let own: Vec<String> = db
            .faces()
            .filter_map(|face| Some(face.families.first()?.0.clone()))
            .collect();
        #[cfg(feature = "system-fonts")]
        if let Some(system) = &stack.system {
            for face in system.db.faces() {
                db.push_face_info(face.clone());
            }
        }
        if db.is_empty() {
            return Err(TextError::NoFonts);
        }
        let faces: Vec<FontFace> = db
            .faces()
            .map(|face| FontFace {
                family: face
                    .families
                    .first()
                    .map(|(family, _)| family.clone())
                    .unwrap_or_else(|| "Unknown".into()),
                post_script_name: face.post_script_name.clone(),
                weight: face.weight.0,
                italic: !matches!(face.style, fontdb::Style::Normal),
                monospaced: face.monospaced,
            })
            .collect();
        let default_family = stack
            .default_family
            .clone()
            .or_else(|| faces.first().map(|face| face.family.clone()))
            .ok_or(TextError::NoFonts)?;
        db.set_sans_serif_family(default_family.clone());
        db.set_serif_family(default_family.clone());
        if let Some(monospace) = stack.default_monospace.clone().or_else(|| {
            faces
                .iter()
                .find(|face| face.monospaced)
                .map(|face| face.family.clone())
        }) {
            db.set_monospace_family(monospace);
        }
        let families: Vec<&'static str> = own
            .into_iter()
            .map(|family| Box::leak(family.into_boxed_str()) as &'static str)
            .collect();
        let fallback = RegisteredFallback {
            families: Box::leak(families.into_boxed_slice()),
            #[cfg(feature = "system-fonts")]
            system: stack.system.is_some(),
        };
        let font_system =
            FontSystem::new_with_locale_and_db_and_fallback(locale.clone(), db, fallback);
        Ok(Self {
            font_system,
            faces,
            default_family,
            locale,
            layouts: HashMap::new(),
            layout_order: VecDeque::new(),
            hasher: RandomState::new(),
            layout_capacity: 512,
            stats: LayoutStats::default(),
        })
    }

    pub fn default_family(&self) -> &str {
        &self.default_family
    }

    pub fn locale(&self) -> &str {
        &self.locale
    }

    pub fn faces(&self) -> &[FontFace] {
        &self.faces
    }

    pub fn layout_stats(&self) -> LayoutStats {
        LayoutStats {
            cache_entries: self.layout_order.len(),
            ..self.stats
        }
    }

    pub fn set_layout_cache_capacity(&mut self, capacity: usize) {
        self.layout_capacity = capacity.max(16);
        self.trim_layouts();
    }

    /// Shapes and caches text. `width` enables wrapping and alignment within
    /// that physical width; `None` measures the natural single-line width.
    pub fn layout(
        &mut self,
        text: &str,
        style: &TextStyle,
        width: Option<f32>,
    ) -> TextResult<SharedLayout> {
        self.stats.calls += 1;
        check(style, width)?;
        let bits = width.map(f32::to_bits);
        let key = self.hasher.hash_one((text, style.key(), bits));
        let mut found = self.layouts.get(&key).into_iter().flatten();
        let same = |(width, layout): &&(Option<u32>, SharedLayout)| {
            *width == bits && layout.text() == text && layout.style() == style
        };
        if let Some((_, layout)) = found.find(same) {
            self.stats.cache_hits += 1;
            return Ok(layout.clone());
        }
        let layout = Arc::new(TextLayout::shape(
            &mut self.font_system,
            text,
            style,
            width,
        )?);
        self.trim_layouts();
        let same_hash = self.layouts.entry(key).or_default();
        same_hash.push((bits, layout.clone()));
        self.layout_order.push_back(key);
        Ok(layout)
    }

    /// Shapes text without keeping it: for callers with a cache of their
    /// own, such as a view of a large document. [`Self::layout`] otherwise.
    pub fn shape(
        &mut self,
        text: &str,
        style: &TextStyle,
        width: Option<f32>,
    ) -> TextResult<TextLayout> {
        self.stats.calls += 1;
        check(style, width)?;
        TextLayout::shape(&mut self.font_system, text, style, width)
    }

    /// Measures the natural (unwrapped) extent of text.
    pub fn measure(&mut self, text: &str, style: &TextStyle) -> TextResult<(f32, f32)> {
        let layout = self.layout(text, style, None)?;
        Ok((layout.width(), layout.height()))
    }

    pub(crate) fn font_system_mut(&mut self) -> &mut FontSystem {
        &mut self.font_system
    }

    fn trim_layouts(&mut self) {
        while self.layout_order.len() >= self.layout_capacity
            && let Some(key) = self.layout_order.pop_front()
            && let Some(same_hash) = self.layouts.get_mut(&key)
        {
            same_hash.remove(0);
            if same_hash.is_empty() {
                self.layouts.remove(&key);
            }
        }
    }
}

/// Deterministic fallback over the caller's registered faces. cosmic-text's
/// platform lists are not consulted, so a given `FontStack` produces the same
/// face order on every host.
struct RegisteredFallback {
    families: &'static [&'static str],
    /// Continue with the platform's usual fonts for each script.
    #[cfg(feature = "system-fonts")]
    system: bool,
}

impl Fallback for RegisteredFallback {
    fn common_fallback(&self) -> &[&'static str] {
        #[cfg(feature = "system-fonts")]
        if self.system && self.families.is_empty() {
            return cosmic_text::PlatformFallback.common_fallback();
        }
        self.families
    }

    fn forbidden_fallback(&self) -> &[&'static str] {
        &[]
    }

    fn script_fallback(&self, script: Script, locale: &str) -> &[&'static str] {
        #[cfg(feature = "system-fonts")]
        if self.system {
            return cosmic_text::PlatformFallback.script_fallback(script, locale);
        }
        let _ = (script, locale);
        self.families
    }
}

struct FontBytes(Arc<[u8]>);

impl AsRef<[u8]> for FontBytes {
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}

impl std::fmt::Debug for FontBytes {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("FontBytes")
            .field("len", &self.0.len())
            .finish()
    }
}
