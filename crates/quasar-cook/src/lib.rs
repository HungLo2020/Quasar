#![doc = include_str!("../README.md")]
#![forbid(unsafe_code)]
mod cache;
mod cli;
mod cook;
mod models;
mod output;
mod processor;
mod settings;
#[cfg(feature = "shaders")]
mod shaders;
mod source;
mod textures;

pub use cli::cli;
pub(crate) use cook::at_once;
pub use cook::{CookOptions, CookReport, CookState, CookedFile, Cooker, OnFile};
pub use models::{ModelSettings, Models};
pub use output::{MANIFEST, Manifest, ManifestFile};
pub use processor::{Job, Processor};
pub use settings::{CookSettings, Rule, SETTINGS_FILE, Target};
#[cfg(feature = "shaders")]
pub use shaders::{ShaderSettings, Shaders};
pub use textures::{Effort, Packing, TextureSettings, TextureUse, Textures, pack};
