//! Console, cvars and remote control for `quasar-runtime` apps.
//!
//! * [`cvars`]: typed console variables with flags, defaults, command-line
//!   and environment overrides and change messages. MattMC's `MATTMC_*`
//!   switches and Black Ops' dvars map onto them (see `docs/tools.md`).
//! * [`console`]: a command registry and a console that executes lines
//!   (`set fov 90; step 10`) with built-in commands.
//! * [`remote`]: the remote-control API, line-delimited JSON over a local
//!   TCP socket or stdin. The editor, CLI scripts and AI agents all drive a
//!   game through it, which meets REQUIREMENTS.md items 5, 6 and 8.
//!
//! Add [`ToolsPlugin`] to get all three (the socket is opt-in).

pub mod console;
pub mod cvars;
pub mod remote;

pub use console::{CommandFn, CommandOutput, Console, ConsoleCommands, ConsoleExt};
pub use cvars::{Cvar, CvarChanged, CvarError, CvarFlags, CvarValue, Cvars};
pub use remote::{RemoteControl, RemoteControlPlugin, RemoteExt, RemoteQueryFn};

use quasar_runtime::prelude::*;

/// Cvars, the console and its built-in commands.
#[derive(Default)]
pub struct ToolsPlugin;

impl Plugin for ToolsPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Cvars>()
            .add_message::<CvarChanged>()
            .init_resource::<Console>()
            .init_resource::<ConsoleCommands>()
            .add_systems(InputSchedule, console::run_console);
        console::register_builtins(app);
    }
}
