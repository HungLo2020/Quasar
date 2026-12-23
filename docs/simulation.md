# Deterministic simulation

`quasar-sim` records the inputs of a game and replays them exactly. If a replay
goes differently, it tells you the first tick that did. Use it for replays,
for reproducing bugs, for regression tests, and as the base of
[lockstep and rollback multiplayer](networking.md#lockstep-and-rollback).

It has no components: your simulation is a type that implements `Simulation`.
In the `quasar` crate it is the feature `sim`.

## Recording and replaying

```rust
use quasar_sim::{
    Recorder, Replay, ReplayError, Simulation, SimulationConfig, StateHash, StateHasher, Tick,
};

struct Game { score: u64 }

impl Simulation for Game {
    type Input = u8;
    type Snapshot = u64;
    type Error = std::convert::Infallible;

    fn update(&mut self, _tick: Tick, input: &u8) -> Result<(), Self::Error> {
        self.score += u64::from(*input);
        Ok(())
    }
    fn state_hash(&self) -> StateHash {
        let mut hasher = StateHasher::new();
        hasher.write_u64(self.score);
        hasher.finish()
    }
    fn snapshot(&self) -> u64 {
        self.score
    }
    fn restore(&mut self, state: &u64) -> Result<(), Self::Error> {
        self.score = *state;
        Ok(())
    }
}

// Version of the rules, random seed, and a name for the level or match.
let config = SimulationConfig::new(1, 0x5eed, "level-1");
let mut recorder = Recorder::new(Game { score: 0 }, config);
for input in [3, 0, 7] {
    recorder.tick(input)?;
}

let mut replay = Replay::new(Game { score: 0 }, recorder.journal().clone())?;
match replay.run_to_end() {
    Ok(summary) => println!("{} ticks match", summary.ticks),
    Err(ReplayError::Divergence(d)) => println!("differs from tick {}", d.tick),
    Err(error) => return Err(error.into()),
}
```

After every tick the recorder stores the input and a hash of the state in a
`Journal`. The replay applies the same inputs and compares the hashes, so
`state_hash` must cover everything that affects the game.

- `Replay::with_expected_config` refuses a journal with another version, seed or
  name. Raise the version when you change the rules.
- `Replay::step` applies one tick. `seek` jumps to a tick by replaying from the
  start, so it takes longer the further it goes.
- Turn on the feature `serde` to save journals to a file.
- The feature `jobs` adds `Replay::into_jobs`, which checks a replay on a
  [job pool](jobs.md).

## Snapshots

`Recorder::snapshot` captures the state at the current tick. `restore` goes back
to it and removes the later ticks from the journal. It rejects a snapshot from
another recording.

## Keeping a game deterministic

The same inputs give the same result only if your code allows it:

- Take random numbers from `SimulationConfig::rng`, or from `rng_for("name")` for
  separate streams. Keep the generator in the game state and hash it with
  `StateHasher::write_rng`.
- Don't read the wall clock or the frame time in `update`.
- Don't let the result depend on the iteration order of a `HashMap`.
- Floating-point results can differ between processors and compilers. Replays
  on the same build are safe. Across machines, use integers or test your targets.

## Running at a fixed rate

`ScheduledSimulation` turns frame times into ticks. `advance(frame_time, input)`
runs the ticks that are due and calls the closure for each one's input;
`advance_ticks` runs an exact number, for tests.

If you draw faster than you tick, `interp::Interpolation` smooths the movement.
Record positions before each tick, then blend when drawing:

```rust
use quasar_sim::interp::Interpolation;

let mut smooth = Interpolation::<u32, [f32; 2]>::new()
    // Don't slide across the level after a teleport.
    .with_snap(|a, b| (a[0] - b[0]).hypot(a[1] - b[1]) > 4.0);

let mut position = [0.0, 0.0];
smooth.record(7, [(1, position)]); // before tick 7
position = [1.0, 0.0]; // tick 7
let drawn = smooth.blend(8, &1, &position, 0.25); // [0.25, 0.0]
```

The last argument is `ScheduledSimulation::interpolation`. Blend angles with
`interp::blend_angle`. Games made with components have this
[built in](components.md).
