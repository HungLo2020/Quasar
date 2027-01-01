//! Many pictures from files, loaded and shrunk in the background.
//!
//! A page of covers asks a [`PictureLoader`] for each picture in view by path
//! and size, every frame. The loader answers at once with what it has, reads
//! and shrinks the rest on its own threads, forgets what has scrolled away,
//! and keeps recent pictures within a memory limit. Pictures are
//! straight-alpha RGBA and nothing here needs a GPU.
//!
//! ```no_run
//! use quasar_pictures::{Fit, PictureLoader, PictureState};
//!
//! let mut pictures = PictureLoader::new(Default::default())?;
//! // Each frame:
//! pictures.begin_frame();
//! match pictures.want("covers/pong.png", (200, 300), Fit::Cover) {
//!     PictureState::Ready(picture) => println!("draw {}", picture.id),
//!     PictureState::Loading => println!("draw a placeholder"),
//!     PictureState::Failed => println!("draw a placeholder, for good"),
//! }
//! pictures.end_frame();
//! # Ok::<(), quasar_jobs::JobError>(())
//! ```
//!
//! [`pack`] and [`Packer`] find places for pictures of different sizes in one
//! texture.
#![forbid(unsafe_code)]
#[cfg(feature = "files")]
mod decode;
#[cfg(feature = "files")]
mod loader;
mod pack;
#[cfg(feature = "packed")]
mod packed;
mod pixels;
#[cfg(feature = "files")]
mod shrink;

#[cfg(feature = "files")]
pub use decode::{can_read, decode, size};
#[cfg(feature = "files")]
pub use loader::{Picture, PictureConfig, PictureLoader, PictureState, PictureStats};
pub use pack::{PackError, PackOptions, Packed, Packer, pack};
#[cfg(feature = "packed")]
pub use packed::{PackedFormat, PackedPicture};
pub use pixels::{PictureError, Pixels};
#[cfg(feature = "files")]
pub use shrink::{Fit, shrink};
