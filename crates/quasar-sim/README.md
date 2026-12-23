# quasar-sim

Input recording, replays and snapshots for deterministic games, part of
[Quasar](../../README.md). A replay compares a hash of the state after every
tick and reports the first one that differs. It works without the rest of the
engine.

```rust
use quasar_sim::{Recorder, Replay, Simulation, SimulationConfig, StateHash, Tick};

struct Game { score: u64 }

impl Simulation for Game {
    type Input = u8;
    type Snapshot = u64;
    type Error = std::convert::Infallible;

    fn update(&mut self, _: Tick, input: &u8) -> Result<(), Self::Error> {
        self.score += u64::from(*input);
        Ok(())
    }
    fn state_hash(&self) -> StateHash { StateHash::new(self.score) }
    fn snapshot(&self) -> u64 { self.score }
    fn restore(&mut self, state: &u64) -> Result<(), Self::Error> {
        self.score = *state;
        Ok(())
    }
}

let mut recorder = Recorder::new(Game { score: 0 }, SimulationConfig::new(1, 0x5eed, "level-1"));
recorder.tick(3)?;
let mut replay = Replay::new(Game { score: 0 }, recorder.journal().clone())?;
assert_eq!(replay.run_to_end()?.ticks, 1);
```

```toml
quasar-sim = { git = "https://github.com/HungLo2020/Quasar" }
```

| Feature | Default | |
|---|---|---|
| `serde` | no | Save and load journals |
| `jobs` | no | Check a replay on a `quasar-jobs` pool |

Run `cargo run -p quasar-sim --example replay` to see a mismatch being found. For
multiplayer on top of it, see [`quasar-net`](../quasar-net/README.md).

Guide: [Deterministic simulation](../../docs/simulation.md)
