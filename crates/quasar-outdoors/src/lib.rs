//! Skies, weather and water with waves, for a renderer and a game's rules
//! alike: what they look like at any moment, and how deep something is in.
//! Nothing here draws, and nothing knows entities.
//!
//! ```
//! use quasar_outdoors::{Sky, SkyNow, Water, WaterSurface, WeatherKind};
//! use quasar_math::Vec3;
//!
//! // The sky in the evening, in the rain.
//! let rain = WeatherKind::built_in("rain").unwrap();
//! let now = SkyNow::at(&Sky::default(), 18.5, Some(&rain), 0.0);
//! assert!(now.clouds > 0.9);
//!
//! // The sea after ten seconds, in some wind.
//! let sea = WaterSurface::new(&Water::sea(), Vec3::ZERO, [4.0, 0.0], 10.0);
//! assert!(sea.depth(Vec3::new(3.0, -5.0, 0.0)) > 4.0);
//! ```
pub mod sky;
pub mod water;
pub mod weather;

pub use sky::{BodyNow, MAX_BODIES, Sky, SkyBody, SkyColors, SkyLight, SkyNow};
pub use water::{RiverPoint, Soaked, Water, WaterSurface};
pub use weather::{Weather, WeatherKind, WeatherNow, WeatherRun, read_weather};
