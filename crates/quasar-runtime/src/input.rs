//! Input as a resource.

use quasar_ecs::prelude::*;
use quasar_input::FrameInput;

/// This frame's input snapshot (a resource). The windowed runner fills it
/// from the window; headless apps and scripted sessions write it themselves
/// (see `quasar-test`).
#[derive(Resource, Default, Debug, Clone)]
pub struct Input(pub FrameInput);
