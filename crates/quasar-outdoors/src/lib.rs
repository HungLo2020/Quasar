//! Skies, what is in the air, and water with waves, for a renderer and a game's rules
//! alike: what they look like at any moment, and how deep something is in.
//! Nothing here draws, and nothing knows entities.
//!
//! ```
//! use quasar_outdoors::{Atmosphere, Sky, SkyNow, Water, WaterSurface};
//! use quasar_math::Vec3;
//!
//! // The sky in the evening, in the rain.
//! let rain = Atmosphere { clouds: 0.9, gloom: 0.6, rain: 0.5, ..Atmosphere::default() };
//! let now = SkyNow::at(&Sky::default(), 18.5, Some(&rain));
//! assert!(now.clouds > 0.8);
//!
//! // The sea after ten seconds, in some wind.
//! let sea = WaterSurface::new(&Water::sea(), Vec3::ZERO, [4.0, 0.0], 10.0);
//! assert!(sea.depth(Vec3::new(3.0, -5.0, 0.0)) > 4.0);
//! ```
pub mod air;
pub mod atmosphere;
pub mod sky;
pub mod water;

pub use air::{AIR_AROUND, AIR_UP, Air, AirNow, AirView, air_view};
pub use atmosphere::Atmosphere;
pub use sky::{BodyNow, MAX_BODIES, Sky, SkyBody, SkyColors, SkyLight, SkyNow, Sunward};
pub use water::{RiverPoint, Soaked, Water, WaterSurface};
