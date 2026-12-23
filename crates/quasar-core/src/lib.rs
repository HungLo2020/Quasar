//! Device-independent timing utilities, deterministic random numbers,
//! coordinate hashes and noise, and game-feel helpers. No window, renderer,
//! or application loop required.
pub mod feel;
pub mod hash;
pub mod noise;
pub mod ordered;
pub mod policy;
mod rng;
mod timing;
mod viewport;

pub use feel::{HitStop, Trauma, TraumaSettings};
pub use hash::{FxBuildHasher, FxHashMap, FxHashSet, FxHasher};
pub use noise::{Fractal, Noise};
pub use ordered::{OrderedMap, OrderedSet};
pub use policy::{MathPolicy, RandomSource, StdMath};
pub use rng::{Rng, ZeroStateError, splitmix64};
pub use timing::{AdvanceReport, BacklogPolicy, FixedStep, FixedStepConfig};
pub use viewport::{DisplayOptions, Filter, Scaling, Viewport};
