//! Validated virtual asset paths, mounts, typed loading, dependency metadata and
//! a bounded cache.
//!
//! `quasar-assets` is synchronous and headless. It reads through an
//! [`AssetSource`], so games can mount a Cargo checkout, a finished game's `app`
//! directory, a memory fixture, or an embedded archive without an editor,
//! generated build step, or global registry. Assets do not need to live in Git.
//!
//! ```
//! use quasar_assets::{Asset, AssetLoader, AssetServer, LoadContext, MemorySource};
//! use std::sync::Arc;
//!
//! #[derive(Debug)]
//! struct Text(String);
//! impl Text {
//!     fn as_str(&self) -> &str { &self.0 }
//! }
//! impl Asset for Text {}
//!
//! struct TextLoader;
//! impl AssetLoader for TextLoader {
//!     type Asset = Text;
//!     fn load(&self, context: &LoadContext<'_>) -> Result<Text, quasar_assets::AssetError> {
//!         Ok(Text(String::from_utf8_lossy(context.bytes()).into_owned()))
//!     }
//! }
//!
//! let mut source = MemorySource::new("fixture");
//! source.insert("greeting.txt", b"hello".to_vec()).unwrap();
//! let mut server = AssetServer::new();
//! server.register(TextLoader);
//! server.mount("", Arc::new(source)).unwrap();
//! let text = server.load::<TextLoader>("greeting.txt").unwrap();
//! assert_eq!(text.as_str(), "hello");
//! ```
#[cfg(feature = "async")]
mod async_runtime;
pub mod drafts;
mod error;
mod files;
#[cfg(feature = "gltf")]
mod gltf_loader;
#[cfg(feature = "hot-reload")]
mod hot_reload;
mod layers;
mod loader;
#[cfg(feature = "model")]
pub mod model;
#[cfg(feature = "levels")]
mod model_levels;
#[cfg(feature = "packed-models")]
mod model_packed;
#[cfg(feature = "voxel")]
pub mod voxel;
#[cfg(feature = "gltf")]
pub use gltf_loader::GltfLoader;
#[cfg(feature = "bundle")]
pub mod bundle;
mod path;
mod server;
mod source;
pub mod stream;
#[cfg(feature = "zip")]
mod zip_source;

#[cfg(feature = "async")]
pub use async_runtime::{
    AsyncAssetServer, AsyncConfig, AsyncInvalidation, AsyncLoaded, AsyncRequest, AsyncTask,
};
pub use error::{AssetError, AssetErrorKind};
pub use files::{AssetCache, AssetFiles, Cached, ReadAhead, Seen};
#[cfg(feature = "hot-reload")]
pub use hot_reload::{AssetWatcher, WatchBatch, watchers_for_server};
pub use layers::{AssetCopy, CopyResult, Layer, LayeredSource};
pub use loader::{Asset, AssetLoader, Bytes, BytesLoader, LoadContext};
pub use path::{AssetPath, StableId};
pub use server::{AssetId, AssetServer, CacheBudget, CacheStats, Handle, InvalidationReport};
pub use source::{AssetSource, FileSource, InFolder, MemorySource};
#[cfg(feature = "zip")]
pub use zip_source::ZipSource;

pub(crate) use loader::ErasedLoader;
pub(crate) use source::SharedSource;

/// How the name of a file ends that says more about a model: a JSON object
/// whose `model` is the path of the glTF file. What else is in it is for
/// others, such as `quasar_animation::model::ModelFile`.
pub const MODEL_FILE: &str = ".model.json";
