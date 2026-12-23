//! Quasar's parity harness.
//!
//! What a game needs to prove that a change did what it should and nothing
//! else, for any `quasar-runtime` game:
//!
//! * [`script`]: scripted input, applied by frame number, headless or
//!   windowed.
//! * [`lockstep`]: advance several apps (a server and bots) tick by tick in a
//!   fixed order, exchanging data between ticks.
//! * [`gate`]: capture gates that wait until the world has settled.
//! * [`image`]: golden-image comparison with tolerances and diff images.
//! * [`verify`]: verify mode, which runs an old and a new implementation of
//!   a step on the same state, compares their results and applies one, as
//!   an ECS step or inline with a plain [`Verifier`].
//! * `check` (feature `check`): `check::SideBySide` and `check::CheckPlugin`
//!   compare a game with another version of it, or with a recording, after
//!   every tick.
//! * `conformance` (feature `voxel`): checks of a game's own block storage
//!   and light rules.

#[cfg(feature = "check")]
pub mod check;
#[cfg(feature = "voxel")]
pub mod conformance;
pub mod gate;
pub mod image;
pub mod lockstep;
pub mod script;
pub mod verify;

pub use gate::{GateTimeout, run_until};
pub use image::{GoldenImage, ImageDiff, PIXEL_DIFF_SAMPLES, PixelDiff, RgbaImage, Tolerance};
pub use lockstep::LockStep;
pub use script::{InputScript, ScriptError, ScriptedInput, ScriptedInputPlugin};
pub use verify::{Authority, Verifier, VerifyExt, VerifyMismatch, VerifyReport, VerifySettings};
