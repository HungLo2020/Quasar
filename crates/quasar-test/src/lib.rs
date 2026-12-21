//! Quasar's parity harness.
//!
//! MattMC proves every change against a reference build with scripted bot
//! sessions, saved-state diffs and image comparisons. This crate makes those
//! tools engine features for any `quasar-runtime` game:
//!
//! * [`script`]: scripted input, applied by frame number, headless or
//!   windowed.
//! * [`lockstep`]: advance several apps (a server and bots) tick by tick in a
//!   fixed order, exchanging data between ticks.
//! * [`gate`]: capture gates that wait until the world has settled.
//! * [`image`]: golden-image comparison with tolerances and diff images.
//! * [`state`]: saved-state diffs (byte buffers, keyed dumps, tick journals).
//! * [`verify`]: verify mode, which runs an old and a new implementation of
//!   a step on the same state, compares their results and applies one, as
//!   an ECS step or inline with a plain [`Verifier`].

pub mod gate;
pub mod image;
pub mod lockstep;
pub mod script;
pub mod state;
pub mod verify;

pub use gate::{GateTimeout, run_until};
pub use image::{GoldenImage, ImageDiff, PIXEL_DIFF_SAMPLES, PixelDiff, RgbaImage, Tolerance};
pub use lockstep::LockStep;
pub use script::{InputScript, ScriptError, ScriptedInput, ScriptedInputPlugin};
pub use state::{ByteDiff, StateDump, diff_bytes};
pub use verify::{Authority, Verifier, VerifyExt, VerifyMismatch, VerifyReport, VerifySettings};
