//! Fonts installed on the computer (feature `system-fonts`).
use crate::FontStack;
use cosmic_text::fontdb::Database;
use std::collections::BTreeMap;
use std::sync::Arc;

/// One installed font family.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FontFamily {
    pub name: String,
    /// Every letter is equally wide, as code and terminals want.
    pub monospaced: bool,
}

/// The fonts installed on this computer.
///
/// Games usually ship their own fonts and look the same everywhere; a desktop
/// program can ask for these instead with [`FontStack::with_system_fonts`].
/// Scanning reads the header of every font file, so do it once and keep the
/// result. Font files are opened only when a letter from them is needed.
#[derive(Clone, Debug)]
pub struct SystemFonts {
    pub(crate) db: Arc<Database>,
    normal: Option<String>,
    monospace: Option<String>,
}

/// Families to try when the system names none that is installed.
const NORMAL: [&str; 8] = [
    "Segoe UI",
    "Helvetica Neue",
    "Noto Sans",
    "Inter",
    "Cantarell",
    "DejaVu Sans",
    "Liberation Sans",
    "Arial",
];
const MONOSPACE: [&str; 7] = [
    "Cascadia Mono",
    "Consolas",
    "Menlo",
    "Noto Sans Mono",
    "DejaVu Sans Mono",
    "Liberation Mono",
    "Courier New",
];

impl SystemFonts {
    /// Finds the installed fonts: through the fontconfig files on Linux, and
    /// in the system's and the person's font folders elsewhere.
    pub fn scan() -> Self {
        let mut db = Database::new();
        db.load_system_fonts();
        Self::from_db(db)
    }

    fn from_db(db: Database) -> Self {
        let mut fonts = Self {
            db: Arc::new(db),
            normal: None,
            monospace: None,
        };
        let [normal, monospace] = configured();
        fonts.normal = fonts.pick(&normal, &NORMAL, |_| true);
        fonts.monospace = fonts.pick(&monospace, &MONOSPACE, |family| family.monospaced);
        fonts
    }

    /// The first configured family that is installed, else a well-known one, else
    /// any that fits.
    fn pick(
        &self,
        configured: &[String],
        known: &[&str],
        fits: impl Fn(&FontFamily) -> bool,
    ) -> Option<String> {
        configured
            .iter()
            .map(String::as_str)
            .chain(known.iter().copied())
            .find_map(|name| self.find(name))
            .or_else(|| {
                let any = self.families().into_iter().find(|family| fits(family))?;
                Some(any.name)
            })
    }

    /// The installed spelling of a family name, whatever its capitals.
    pub fn find(&self, name: &str) -> Option<String> {
        self.db
            .faces()
            .flat_map(|face| &face.families)
            .map(|(family, _)| family)
            .find(|family| family.eq_ignore_ascii_case(name))
            .cloned()
    }

    /// Every family by name, for a font picker.
    pub fn families(&self) -> Vec<FontFamily> {
        let mut families: BTreeMap<&str, bool> = BTreeMap::new();
        for face in self.db.faces() {
            // Hidden system families start with a dot on macOS.
            if let Some((name, _)) = face.families.first()
                && !name.starts_with('.')
            {
                *families.entry(name).or_default() |= face.monospaced;
            }
        }
        families
            .into_iter()
            .map(|(name, monospaced)| FontFamily {
                name: name.to_owned(),
                monospaced,
            })
            .collect()
    }

    /// The family for ordinary text.
    pub fn default_family(&self) -> Option<&str> {
        self.normal.as_deref()
    }

    /// The family for code.
    pub fn default_monospace(&self) -> Option<&str> {
        self.monospace.as_deref()
    }

    pub fn is_empty(&self) -> bool {
        self.db.is_empty()
    }
}

/// The families the computer's fontconfig files name for normal text and for
/// code, best first. Empty where fontconfig is not used.
#[cfg(all(unix, not(any(target_os = "macos", target_os = "android"))))]
fn configured() -> [Vec<String>; 2] {
    use std::path::{Path, PathBuf};
    let mut config = fontconfig_parser::FontConfig::default();
    let var = |key: &str| std::env::var_os(key).map(PathBuf::from);
    if let Some(file) = var("FONTCONFIG_FILE") {
        let _ = config.merge_config(&file);
    } else {
        if let Some(folder) = var("XDG_CONFIG_HOME").or_else(|| Some(var("HOME")?.join(".config")))
        {
            let _ = config.merge_config(&folder.join("fontconfig/fonts.conf"));
        }
        let _ = config.merge_config(Path::new("/etc/fonts/fonts.conf"));
    }
    ["sans-serif", "monospace"].map(|wanted| {
        let rules = || {
            config
                .aliases
                .iter()
                .filter(|rule| rule.alias.eq_ignore_ascii_case(wanted))
        };
        // As fontconfig ranks them: every rule's `prefer`, then the rest.
        rules()
            .flat_map(|rule| &rule.prefer)
            .chain(rules().flat_map(|rule| rule.accept.iter().chain(&rule.default)))
            .cloned()
            .collect()
    })
}

#[cfg(not(all(unix, not(any(target_os = "macos", target_os = "android")))))]
fn configured() -> [Vec<String>; 2] {
    Default::default()
}

impl FontStack {
    /// Adds every installed font. The system's normal and monospace families
    /// become the defaults unless this stack names its own, and letters
    /// missing from the chosen font come from the others, as in other
    /// programs on this computer.
    pub fn with_system_fonts(&mut self, fonts: &SystemFonts) -> &mut Self {
        if self.fonts.is_empty() && self.default_family.is_none() {
            self.default_family.clone_from(&fonts.normal);
        }
        if self.default_monospace.is_none() {
            self.default_monospace.clone_from(&fonts.monospace);
        }
        self.system = Some(fonts.clone());
        self
    }
}
