//! Input as a resource.

use quasar_ecs::prelude::*;
use quasar_input::{Bindings, FrameInput, InputCommand, InputState, KeyLayout};

/// This frame's input snapshot (a resource every [`crate::App`] has). The
/// windowed runner fills it from the window; without a window it is empty
/// unless something writes it: a script (`quasar-test`) or [`VirtualInput`]
/// (remote control, the editor's play mode).
///
/// `Input` and `Frame` systems see a press for one frame. Tick systems
/// (`PreTick`, `FixedTick`, `PostTick`) see it for exactly one tick, also
/// when no tick was due in the frame the key went down.
#[derive(Resource, Default, Debug, Clone)]
pub struct Input(pub FrameInput);

/// The letters on the player's own keyboard (a resource), for key names on a
/// controls screen: `key.display_name_for_layout(&layout.0)`. Changes when
/// the player switches to another layout. Empty without a window, which gives
/// the names of a US keyboard.
#[derive(Resource, Default, Debug, Clone, PartialEq, Eq)]
pub struct KeyboardLayout(pub KeyLayout);

/// Action bindings for the app's input (a resource). Installed when the
/// window is created; [`ActionBindings::set`] installs new bindings from
/// the next frame (for a controls screen).
#[derive(Resource, Clone, Debug)]
pub struct ActionBindings {
    pub(crate) bindings: Bindings,
    pub(crate) generation: u64,
}

impl ActionBindings {
    /// Wraps bindings.
    pub fn new(bindings: Bindings) -> Self {
        Self {
            bindings,
            generation: 1,
        }
    }

    /// The current bindings.
    pub fn get(&self) -> &Bindings {
        &self.bindings
    }

    /// Replaces the bindings.
    pub fn set(&mut self, bindings: Bindings) {
        self.bindings = bindings;
        self.generation += 1;
    }
}

/// A player made of [`InputCommand`]s (a resource): agents, scripts, remote
/// control (the `input` command) and the editor's play mode play the game
/// through it. It uses the app's [`ActionBindings`].
///
/// `run_windowed` adds it to the window's own input and [`crate::run_headless`]
/// uses it alone, both from the frame after it was given commands. Hosts
/// with their own loop call [`VirtualInput::fill`] before each frame.
#[derive(Resource, Debug, Default)]
pub struct VirtualInput {
    state: InputState,
    /// Taps and clicks to let go of after the next frame.
    releases: Vec<InputCommand>,
    bindings_generation: u64,
    frames: u64,
}

impl VirtualInput {
    /// Gives a command for the next frame.
    pub fn apply(&mut self, command: &InputCommand) {
        self.releases.extend(self.state.apply(command));
    }

    /// The state behind it (what is held, pending presses).
    pub fn state(&self) -> &InputState {
        &self.state
    }

    /// Writes the pending input into the app's [`Input`], replacing what is
    /// there, and moves on to the next frame. Does nothing without a
    /// `VirtualInput` resource.
    pub fn fill(world: &mut World) {
        Self::next(world, |input, frame| *input = frame);
    }

    /// Like [`Self::fill`], on top of what the window wrote.
    #[cfg(feature = "desktop")]
    pub(crate) fn merge(world: &mut World) {
        Self::next(world, |input, frame| input.merge(&frame));
    }

    fn next(world: &mut World, write: impl FnOnce(&mut FrameInput, FrameInput)) {
        let Some(mut this) = world.remove_resource::<Self>() else {
            return;
        };
        if let Some(bindings) = world.get_resource::<ActionBindings>()
            && bindings.generation != this.bindings_generation
        {
            this.bindings_generation = bindings.generation;
            if let Err(error) = this.state.set_bindings(bindings.bindings.clone()) {
                eprintln!("quasar-runtime: invalid action bindings: {error}");
            }
        }
        this.frames += 1;
        let frame = this.state.frame(this.frames);
        write(&mut world.resource_mut::<Input>().0, frame);
        this.state.consume_edges();
        for release in std::mem::take(&mut this.releases) {
            let _ = this.state.apply(&release);
        }
        world.insert_resource(this);
    }
}
